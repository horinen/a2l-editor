use crate::types::{infer_a2l_type, A2lEntry, Endianness, Variable};
use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;

fn read_file_lossy(path: &std::path::Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("无法读取文件: {}", path.display()))?;
    match String::from_utf8(bytes) {
        Ok(s) => Ok(s),
        Err(err) => {
            eprintln!(
                "警告: 文件包含非 UTF-8 字节，已使用容错解码: {}",
                path.display()
            );
            Ok(String::from_utf8_lossy(err.as_bytes()).into_owned())
        }
    }
}

/// A2L 的数据类型关键字：MEASUREMENT 的类型行、RECORD_LAYOUT 的 FNC_VALUES 里用的那些
const A2L_DATA_TYPES: &[&str] = &[
    "UBYTE", "SBYTE", "UWORD", "SWORD", "ULONG", "SLONG", "A_UINT64", "A_INT64", "FLOAT32_IEEE",
    "FLOAT64_IEEE", "FLOAT16", "FLOAT64", "UFIX16", "UFIX32", "SFIX16", "SFIX32",
];

/// 标定变量定义行里各个位置参数是第几个词（按空白切开后）：
/// `VALUE  地址  RECORD_LAYOUT  [MaxDiff]  转换规则  下限  上限`
///
/// 标定变量的地址、RECORD_LAYOUT、转换规则都写在这一行上；观测变量的类型和规则写在以数据类型
/// 开头的那一行，两边写法不同。解析和改写共用这一份下标
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CharacteristicHead {
    address: usize,
    record_layout: usize,
    compu_method: usize,
}

impl CharacteristicHead {
    /// 按空白切好的一行是不是标定变量定义行；是则给出各参数的下标。
    /// 有没有 MaxDiff 按位置上的词是不是数字区分：MaxDiff 是数字，转换规则是名字
    fn parse(parts: &[&str]) -> Option<Self> {
        // 至少要有：关键字 地址 RECORD_LAYOUT 转换规则
        if parts.len() < 4 || !matches!(parts[0], "VALUE" | "VAL_BLK") {
            return None;
        }
        let compu_method = match (parts[3].parse::<f64>().is_ok(), parts.get(4)) {
            // 第 4 个词是数字、第 5 个不是：中间多了一个 MaxDiff
            (true, Some(next)) if next.parse::<f64>().is_err() => 4,
            _ => 3,
        };
        Some(Self {
            address: 1,
            record_layout: 2,
            compu_method,
        })
    }
}

/// 一行里各个词（按空白切，和 split_whitespace 一致）在行内的字节范围
fn token_ranges(line: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if let Some(from) = start.take() {
                ranges.push((from, idx));
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(from) = start {
        ranges.push((from, line.len()));
    }
    ranges
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariableChanges {
    pub name: Option<String>,
    pub address: Option<String>,
    pub data_type: Option<String>,
    pub var_type: Option<String>,
    pub bit_mask: Option<String>,
    /// 设成哪种字节序：在变量块里写入或替换 BYTE_ORDER。只改这里时其他内容一律不动
    pub byte_order: Option<Endianness>,
    pub compu_method: Option<String>,
    pub f: Option<f64>,
    pub offset: Option<f64>,
    pub unit: Option<String>,
    pub symbol_link: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariableEdit {
    pub action: String,
    pub original_name: String,
    pub changes: Option<VariableChanges>,
    pub entry: Option<A2lEntryInfo>,
    pub export_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2lEntryInfo {
    pub full_name: String,
    pub address: u64,
    pub size: usize,
    pub a2l_type: String,
    pub type_name: String,
    pub bit_offset: Option<usize>,
    pub bit_size: Option<usize>,
    pub symbol_link: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveResult {
    pub modified: usize,
    pub deleted: usize,
    pub added: usize,
    pub skipped: usize,
}

/// 一次解析 A2L 得到的结果：变量和转换规则
#[derive(Debug, Default)]
pub struct ParsedA2l {
    pub variables: Vec<A2lVariable>,
    /// 受支持的转换规则（LINEAR / TAB_VERB / TAB_INTP / IDENTICAL）
    pub compu_methods: Vec<CompuMethod>,
    /// 引用式文字表/插值表的真实项数：规则名 → 项数
    pub tab_ref_pairs: HashMap<String, usize>,
    /// A2L 模块级声明的默认字节序（MOD_COMMON 里的 BYTE_ORDER）；没声明为 None
    pub byte_order_default: Option<Endianness>,
}

/// 一次扫描全部 COMPU_METHOD 得到的规则信息
#[derive(Debug, Default)]
struct CompuScan {
    methods: Vec<CompuMethod>,
    /// 不支持的规则（FORM / RAT_FUNC 等）：名字 → 类型关键字。只读，不参与编辑
    unsupported: HashMap<String, String>,
    /// 引用式文字表/插值表的真实项数：规则名 → 项数
    tab_ref_pairs: HashMap<String, usize>,
}

pub struct A2lGenerator {
    project_name: String,
    module_name: String,
    variables: Vec<Variable>,
    entries: Vec<A2lEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[allow(non_camel_case_types)]
#[serde(rename_all = "UPPERCASE")]
pub enum CompuMethodType {
    LINEAR,
    TAB_VERB,
    TAB_INTP,
    IDENTICAL,
}

impl std::fmt::Display for CompuMethodType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompuMethodType::LINEAR => write!(f, "LINEAR"),
            CompuMethodType::TAB_VERB => write!(f, "TAB_VERB"),
            CompuMethodType::TAB_INTP => write!(f, "TAB_INTP"),
            CompuMethodType::IDENTICAL => write!(f, "IDENTICAL"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabVerbPair {
    pub in_val: f64,
    pub verbal: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabIntpPair {
    pub in_val: f64,
    pub out_val: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompuMethod {
    pub name: String,
    pub conversion_type: CompuMethodType,
    pub unit: String,
    pub description: String,
    pub f: f64,
    pub offset: f64,
    pub verb_pairs: Vec<TabVerbPair>,
    pub default_value: String,
    pub intp_pairs: Vec<TabIntpPair>,
}

impl CompuMethod {
    pub fn linear(name: &str, f: f64, offset: f64, unit: &str) -> Self {
        Self {
            name: name.to_string(),
            conversion_type: CompuMethodType::LINEAR,
            unit: unit.to_string(),
            description: format!("y = {} * x + {}", f, offset),
            f,
            offset,
            verb_pairs: Vec::new(),
            default_value: String::new(),
            intp_pairs: Vec::new(),
        }
    }

    pub fn summary(&self) -> String {
        match self.conversion_type {
            CompuMethodType::LINEAR => format!("y = {} * x + {}", self.f, self.offset),
            CompuMethodType::TAB_VERB => format!("{} 项文字表", self.verb_pairs.len()),
            CompuMethodType::TAB_INTP => format!("{} 项插值表", self.intp_pairs.len()),
            CompuMethodType::IDENTICAL => "无转换".to_string(),
        }
    }

    /// 表类规则自己带的项数（文字表或插值表）；引用式的表这里数不到，要看 ParsedA2l::tab_ref_pairs
    fn pair_count(&self) -> usize {
        match self.conversion_type {
            CompuMethodType::TAB_VERB => self.verb_pairs.len(),
            CompuMethodType::TAB_INTP => self.intp_pairs.len(),
            _ => 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppendResult {
    pub added: usize,
    pub skipped: usize,
    pub existing: usize,
}

pub enum ExportKind {
    Measurement,
    Characteristic,
}

/// 给标定变量换数据类型时，定义行上的 RECORD_LAYOUT 怎么写
#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordLayoutChange {
    /// 当前布局的类型就是目标类型，不用动
    Keep,
    /// 换成文件里现成的这个布局
    Replace(String),
}

#[derive(Debug, Clone)]
pub struct A2lVariable {
    pub name: String,
    pub address: Option<String>,
    pub var_type: String,
    pub data_type: String,
    pub bit_mask: Option<String>,
    pub compu_method: Option<String>,
    pub symbol_link: Option<String>,
    pub f: Option<f64>,
    pub offset: Option<f64>,
    pub unit: Option<String>,
    /// 引用的 COMPU_METHOD 转换类型（LINEAR / TAB_VERB / TAB_INTP / IDENTICAL），
    /// 无转换或引用未定义时为 None
    pub compu_type: Option<String>,
    /// 文字表/插值表的项数，仅 TAB_* 类型有值
    pub compu_pair_count: Option<usize>,
    /// 变量块里显式写的 BYTE_ORDER；没写或认不出为 None，生效值随 A2L 的模块级默认
    pub byte_order: Option<Endianness>,
}

impl A2lGenerator {
    pub fn new(project_name: &str, module_name: &str) -> Self {
        Self {
            project_name: project_name.to_string(),
            module_name: module_name.to_string(),
            variables: Vec::new(),
            entries: Vec::new(),
        }
    }

    pub fn add_variable(&mut self, variable: Variable) {
        self.variables.push(variable);
    }

    pub fn add_variables(&mut self, variables: &[Variable]) {
        self.variables.extend(variables.iter().cloned());
    }

    pub fn add_entry(&mut self, entry: A2lEntry) {
        self.entries.push(entry);
    }

    pub fn add_entries(&mut self, entries: &[A2lEntry]) {
        self.entries.extend(entries.iter().cloned());
    }

    pub fn variable_count(&self) -> usize {
        self.variables.len() + self.entries.len()
    }

    pub fn clear(&mut self) {
        self.variables.clear();
        self.entries.clear();
    }

    pub fn generate(&self) -> String {
        let mut output = String::new();

        output.push_str("/begin ASAP2_VERSION\n");
        output.push_str("  1 71\n");
        output.push_str("/end ASAP2_VERSION\n\n");

        output.push_str(&format!("/begin PROJECT {} \"\"\n", self.project_name));
        output.push_str(&format!("  /begin MODULE {} \"\"\n", self.module_name));

        output.push_str("    /begin CHARACTERISTIC __PLACEHOLDER__ \"\"\n");
        output.push_str("      VALUE 0x0 NO_COMPU_METHOD 0 0 0 0\n");
        output.push_str("    /end CHARACTERISTIC\n\n");

        output.push_str("    /begin COMPU_METHOD\n");
        output.push_str("      NO_COMPU_METHOD \"\" NO_COMPU_VTAB \"\" \"\" \"\"\n");
        output.push_str("    /end COMPU_METHOD\n\n");

        for var in &self.variables {
            output.push_str(&self.generate_measurement(var));
        }

        for entry in &self.entries {
            output.push_str(&Self::generate_measurement_block_with_compu(
                entry,
                None,
                Endianness::Little,
            ));
        }

        output.push_str("  /end MODULE\n");
        output.push_str("/end PROJECT\n");

        output
    }

    fn generate_measurement(&self, var: &Variable) -> String {
        let a2l_type = infer_a2l_type(var.size, &var.type_name);
        let format_str = Self::get_format_string(a2l_type);
        let (min_val, max_val) = Self::get_min_max(a2l_type);

        let mut output = String::new();

        output.push_str(&format!("    /begin MEASUREMENT {} \"\"\n", var.name));
        output.push_str(&format!(
            "      {} NO_COMPU_METHOD 0 0 {} {}\n",
            a2l_type, min_val, max_val
        ));
        output.push_str(&format!("      ECU_ADDRESS 0x{:08X}\n", var.address));
        output.push_str("      ECU_ADDRESS_EXTENSION 0x0\n");
        output.push_str(&format!("      FORMAT \"{}\"\n", format_str));
        output.push_str(&format!("      SYMBOL_LINK \"{}\" 0\n", var.name));
        output.push_str("    /end MEASUREMENT\n\n");

        output
    }

    pub fn generate_measurement_block_with_compu(
        entry: &A2lEntry,
        compu_method: Option<&str>,
        endianness: Endianness,
    ) -> String {
        let a2l_type = entry.a2l_type.as_str();
        let format_str = Self::get_format_string(a2l_type);

        let (min_val, max_val) = if entry.is_bitfield() {
            let size = entry.bit_size.unwrap();
            ("0".to_string(), format!("{}", Self::get_bitfield_max(size)))
        } else {
            let (min, max) = Self::get_min_max(a2l_type);
            (min.to_string(), max.to_string())
        };

        let compu = compu_method.unwrap_or("NO_COMPU_METHOD");
        let mut output = String::new();

        output.push_str(&format!(
            "    /begin MEASUREMENT {} \"\"\n",
            entry.full_name
        ));
        output.push_str(&format!(
            "      {} {} 0 0 {} {}\n",
            a2l_type, compu, min_val, max_val
        ));

        if entry.is_bitfield() {
            let effective_offset = entry.bit_offset.unwrap();
            let bit_size = entry.bit_size.unwrap();
            let mask =
                Self::calculate_bit_mask(effective_offset, bit_size, entry.size * 8, endianness);
            output.push_str(&format!("      BIT_MASK 0x{:X}\n", mask));
        }

        output.push_str(&format!("      ECU_ADDRESS 0x{:08X}\n", entry.address));
        output.push_str("      ECU_ADDRESS_EXTENSION 0x0\n");
        output.push_str(&format!("      FORMAT \"{}\"\n", format_str));
        output.push_str(&format!(
            "      BYTE_ORDER {}\n",
            endianness.byte_order_keyword()
        ));
        if entry.is_bitfield() && entry.symbol_link_name.is_some() {
            let sym_name = entry.symbol_link_name.as_ref().unwrap();
            let sym_offset = entry.symbol_link_offset.unwrap_or(0);
            output.push_str(&format!(
                "      SYMBOL_LINK \"{}\" {}\n",
                sym_name, sym_offset
            ));
        } else {
            let link = &entry.full_name;
            output.push_str(&format!("      SYMBOL_LINK \"{}\" 0\n", link));
        }
        output.push_str("    /end MEASUREMENT\n\n");

        output
    }

    fn generate_characteristic_block_with_record_layout(
        entry: &A2lEntry,
        compu_method: Option<&str>,
        endianness: Endianness,
        record_layout: &str,
    ) -> String {
        let a2l_type = entry.a2l_type.as_str();

        let (min_val, max_val) = if entry.is_bitfield() {
            let size = entry.bit_size.unwrap();
            ("0".to_string(), format!("{}", Self::get_bitfield_max(size)))
        } else {
            let (min, max) = Self::get_min_max(a2l_type);
            (min.to_string(), max.to_string())
        };

        let compu = compu_method.unwrap_or("NO_COMPU_METHOD");
        let mut output = String::new();

        output.push_str(&format!(
            "    /begin CHARACTERISTIC {} \"\"\n",
            entry.full_name
        ));
        output.push_str(&format!(
            "      VALUE 0x{:08X} {} 0 {} {} {}\n",
            entry.address, record_layout, compu, min_val, max_val
        ));
        output.push_str(&format!(
            "      BYTE_ORDER {}\n",
            endianness.byte_order_keyword()
        ));

        if entry.is_bitfield() {
            let effective_offset = entry.bit_offset.unwrap();
            let bit_size = entry.bit_size.unwrap();
            let mask =
                Self::calculate_bit_mask(effective_offset, bit_size, entry.size * 8, endianness);
            output.push_str(&format!("      BIT_MASK 0x{:X}\n", mask));
        }

        output.push_str(&format!(
            "      EXTENDED_LIMITS {} {}\n",
            min_val, max_val
        ));
        if entry.is_bitfield() && entry.symbol_link_name.is_some() {
            let sym_name = entry.symbol_link_name.as_ref().unwrap();
            let sym_offset = entry.symbol_link_offset.unwrap_or(0);
            output.push_str(&format!(
                "      SYMBOL_LINK \"{}\" {}\n",
                sym_name, sym_offset
            ));
        } else {
            output.push_str(&format!("      SYMBOL_LINK \"{}\" 0\n", entry.full_name));
        }
        output.push_str("    /end CHARACTERISTIC\n\n");

        output
    }

    pub fn generate_compu_method_name(f: f64, offset: f64, unit: &str) -> String {
        let format_f = if f == f.trunc() {
            format!("{}", f as i64)
        } else {
            format!("{}", f).replace('.', "_")
        };
        let format_offset = if offset == offset.trunc() {
            format!("{}", offset as i64)
        } else {
            format!("{}", offset).replace('.', "_")
        };
        let offset_sign = if offset < 0.0 { "N" } else { "O" };
        let base = format!(
            "CM_F{}_{}{}",
            format_f,
            offset_sign,
            format_offset.replace('-', "")
        );
        // 单位编入名称，避免同系数不同单位的转换生成重名 COMPU_METHOD
        if unit.is_empty() {
            return base;
        }
        let suffix: String = unit
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let suffix = suffix.trim_matches('_');
        if suffix.is_empty() {
            format!("{}_U", base)
        } else {
            format!("{}_{}", base, suffix)
        }
    }

    pub fn generate_compu_method_block(name: &str, f: f64, offset: f64, unit: &str) -> String {
        let display_unit = if unit.is_empty() { "" } else { unit };
        let format_str = Self::get_format_string_for_compu();
        let description = format!("y = {} * x + {}", f, offset);
        format!(
            "    /begin COMPU_METHOD\n      {} \"{}\"\n      LINEAR \"{}\" \"{}\" \"{}\"\n      COEFFS {} {} 0.0 0.0 0.0 0.0\n    /end COMPU_METHOD\n\n",
            name, description, format_str, display_unit, display_unit, f, offset
        )
    }

    fn get_format_string_for_compu() -> &'static str {
        "%10.4"
    }

    fn get_record_layout(a2l_type: &str) -> &'static str {
        match a2l_type {
            "UBYTE" => "__UByte_Value",
            "SBYTE" => "__SByte_Value",
            "UWORD" => "__UWord_Value",
            "SWORD" => "__SWord_Value",
            "ULONG" => "__ULong_Value",
            "SLONG" => "__SLong_Value",
            "A_UINT64" => "__UInt64_Value",
            "A_INT64" => "__Int64_Value",
            "FLOAT32_IEEE" => "__Float32_Value",
            "FLOAT64_IEEE" => "__Float64_Value",
            _ => "__ULong_Value",
        }
    }

    fn parse_record_layout_names(content: &str) -> HashSet<String> {
        let mut names = HashSet::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("/begin RECORD_LAYOUT") {
                if let Some(name) = rest.split_whitespace().next() {
                    names.insert(name.to_string());
                }
            }
        }
        names
    }

    /// 各数据类型对应的 RECORD_LAYOUT 候选名，按先后试；最后一个和 get_record_layout 相同
    fn record_layout_candidates(a2l_type: &str) -> &'static [&'static str] {
        match a2l_type {
            "UBYTE" => &["UByte", "__UBYTE_Z", "__UBYTE_S", "__UByte_Value"],
            "SBYTE" => &["SByte", "__SBYTE_Z", "__SBYTE_S", "__SByte_Value"],
            "UWORD" => &["UWord", "__UWORD_Z", "__UWORD_S", "__UWord_Value"],
            "SWORD" => &["SWord", "__SWORD_Z", "__SWORD_S", "__SWord_Value"],
            "ULONG" => &["ULong", "__ULONG_Z", "__ULONG_S", "__ULong_Value"],
            "SLONG" => &["SLong", "__SLONG_Z", "__SLONG_S", "__SLong_Value"],
            "A_UINT64" => &["__A_UINT64_Z", "__A_UINT64_S", "__UInt64_Value"],
            "A_INT64" => &["__A_INT64_Z", "__A_INT64_S", "__Int64_Value"],
            "FLOAT32_IEEE" => &["__FLOAT32_IEEE_Z", "__FLOAT32_IEEE_S", "__Float32_Value"],
            "FLOAT64_IEEE" => &["__FLOAT64_IEEE_Z", "__FLOAT64_IEEE_S", "__Float64_Value"],
            _ => &["__ULong_Value"],
        }
    }

    fn get_record_layout_for_content(a2l_type: &str, layouts: &HashSet<String>) -> String {
        Self::record_layout_candidates(a2l_type)
            .iter()
            .find(|name| layouts.contains(**name))
            .copied()
            .unwrap_or_else(|| Self::get_record_layout(a2l_type))
            .to_string()
    }

    /// 给标定变量换数据类型时，定义行上该写哪个 RECORD_LAYOUT。
    ///
    /// 当前布局的类型已经是目标类型：不用动。
    /// 否则找文件里 FNC_VALUES 是目标类型的现成布局：先看候选名（和新增标定变量同一套选法），
    /// 都没有再按文件顺序取第一个。一个都没有时为 None，由调用方报错，不写悬空的布局名
    fn record_layout_for_change(
        new_type: &str,
        current: Option<&str>,
        record_layouts: &[(String, String)],
    ) -> Option<RecordLayoutChange> {
        let has_type = |name: &str| {
            record_layouts
                .iter()
                .any(|(layout, data_type)| layout == name && data_type == new_type)
        };
        if current.is_some_and(has_type) {
            return Some(RecordLayoutChange::Keep);
        }
        Self::record_layout_candidates(new_type)
            .iter()
            .copied()
            .find(|candidate| has_type(candidate))
            .map(str::to_string)
            .or_else(|| {
                record_layouts
                    .iter()
                    .find(|(_, data_type)| data_type == new_type)
                    .map(|(layout, _)| layout.clone())
            })
            .map(RecordLayoutChange::Replace)
    }

    fn line_start_for_pos(content: &str, pos: usize) -> usize {
        let before = &content[..pos];
        if let Some(last_newline) = before.rfind('\n') {
            let line_start = last_newline + 1;
            let prefix = &content[line_start..pos];
            if prefix.chars().all(|c| c.is_whitespace()) {
                return line_start;
            }
        }
        pos
    }

    fn line_end_after_pos(content: &str, pos: usize) -> usize {
        content[pos..]
            .find('\n')
            .map(|offset| pos + offset + 1)
            .unwrap_or(content.len())
    }

    fn variable_insert_pos(content: &str) -> Result<usize> {
        let first_definition_pos = [
            "/begin COMPU_METHOD",
            "/begin COMPU_TAB",
            "/begin COMPU_VTAB",
            "/begin RECORD_LAYOUT",
            "/begin GROUP",
        ]
        .iter()
        .filter_map(|marker| content.find(marker))
        .min();

        let search_end = first_definition_pos.unwrap_or(content.len());
        let search_region = &content[..search_end];
        let last_variable_end = search_region
            .rfind("/end MEASUREMENT")
            .into_iter()
            .chain(search_region.rfind("/end CHARACTERISTIC"))
            .max();

        if let Some(pos) = last_variable_end {
            return Ok(Self::line_end_after_pos(content, pos));
        }

        if let Some(pos) = first_definition_pos {
            return Ok(Self::line_start_for_pos(content, pos));
        }

        content
            .rfind("/end MODULE")
            .map(|pos| Self::line_start_for_pos(content, pos))
            .with_context(|| "无法找到合适的插入位置")
    }

    fn get_format_string(a2l_type: &str) -> &'static str {
        match a2l_type {
            "UBYTE" | "SBYTE" => "%3.0",
            "UWORD" | "SWORD" => "%5.0",
            "ULONG" | "SLONG" => "%10.0",
            "A_UINT64" | "A_INT64" => "%20.0",
            "FLOAT32_IEEE" => "%10.4",
            "FLOAT64_IEEE" => "%16.8",
            _ => "%10.0",
        }
    }

    fn get_min_max(a2l_type: &str) -> (&'static str, &'static str) {
        match a2l_type {
            "UBYTE" => ("0", "255"),
            "SBYTE" => ("-128", "127"),
            "UWORD" => ("0", "65535"),
            "SWORD" => ("-32768", "32767"),
            "ULONG" => ("0", "4294967295"),
            "SLONG" => ("-2147483648", "2147483647"),
            "A_UINT64" => ("0", "18446744073709551615"),
            "A_INT64" => ("-9223372036854775808", "9223372036854775807"),
            "FLOAT32_IEEE" => ("-3.4E38", "3.4E38"),
            "FLOAT64_IEEE" => ("-1.7E308", "1.7E308"),
            _ => ("0", "0"),
        }
    }

    fn calculate_bit_mask(
        bit_offset: usize,
        bit_size: usize,
        container_size_bits: usize,
        endianness: Endianness,
    ) -> u64 {
        let shift = match endianness {
            Endianness::Little => bit_offset,
            Endianness::Big => container_size_bits.saturating_sub(bit_offset + bit_size),
        };
        let field_mask = Self::get_bitfield_max(bit_size);
        match field_mask.checked_shl(shift as u32) {
            Some(mask) => mask,
            None => {
                eprintln!(
                    "警告: 位域超出 64 位 BIT_MASK 表示范围: offset={} size={} container={}",
                    bit_offset, bit_size, container_size_bits
                );
                field_mask.wrapping_shl(shift as u32)
            }
        }
    }

    fn get_bitfield_max(bit_size: usize) -> u64 {
        if bit_size >= 64 {
            u64::MAX
        } else {
            (1u64 << bit_size) - 1
        }
    }

    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let content = self.generate();
        let mut file = std::fs::File::create(path)?;
        file.write_all(content.as_bytes())?;
        Ok(())
    }

    pub fn parse_existing_names(content: &str) -> HashSet<String> {
        let mut names = HashSet::new();
        let mut in_measurement = false;
        let mut in_characteristic = false;

        for line in content.lines() {
            let trimmed = line.trim();

            if trimmed.starts_with("/begin MEASUREMENT") {
                // 从同一行提取变量名，标准格式：/begin MEASUREMENT name ""
                if let Some(rest) = trimmed.strip_prefix("/begin MEASUREMENT") {
                    let name = rest.trim().split_whitespace().next().unwrap_or("");
                    if !name.is_empty() && !name.starts_with('"') {
                        names.insert(name.to_string());
                    }
                }
                in_measurement = true;
                continue;
            }

            if trimmed.starts_with("/begin CHARACTERISTIC") {
                // 从同一行提取变量名，标准格式：/begin CHARACTERISTIC name ""
                if let Some(rest) = trimmed.strip_prefix("/begin CHARACTERISTIC") {
                    let name = rest.trim().split_whitespace().next().unwrap_or("");
                    if !name.is_empty() && !name.starts_with('"') {
                        names.insert(name.to_string());
                    }
                }
                in_characteristic = true;
                continue;
            }

            if trimmed.starts_with("/end MEASUREMENT") {
                in_measurement = false;
                continue;
            }

            if trimmed.starts_with("/end CHARACTERISTIC") {
                in_characteristic = false;
                continue;
            }

            if in_measurement || in_characteristic {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if !parts.is_empty() {
                    let name = parts[0].trim();
                    if !name.is_empty()
                        && !name.starts_with('/')
                        && !name.starts_with('"')
                        && !name.parse::<f64>().is_ok()
                    {
                        names.insert(name.to_string());
                    }
                }
            }
        }

        names
    }

    pub fn append_to_file(
        entries: &[A2lEntry],
        path: &std::path::Path,
        kind: ExportKind,
        endianness: Endianness,
    ) -> Result<AppendResult> {
        let content = read_file_lossy(path)?;

        let existing_names = Self::parse_existing_names(&content);
        let record_layouts = Self::parse_record_layout_names(&content);

        let (to_add, to_skip): (Vec<_>, Vec<_>) = entries
            .iter()
            .partition(|e| !existing_names.contains(&e.full_name));

        let new_blocks: String = to_add
            .iter()
            .map(|e| match kind {
                ExportKind::Measurement => {
                    Self::generate_measurement_block_with_compu(e, None, endianness)
                }
                ExportKind::Characteristic => {
                    let record_layout =
                        Self::get_record_layout_for_content(&e.a2l_type, &record_layouts);
                    Self::generate_characteristic_block_with_record_layout(
                        e,
                        None,
                        endianness,
                        &record_layout,
                    )
                }
            })
            .collect();

        let actual_insert_pos = Self::variable_insert_pos(&content)?;

        let new_content = format!(
            "{}{}{}",
            &content[..actual_insert_pos],
            new_blocks,
            &content[actual_insert_pos..]
        );

        let mut file = std::fs::File::create(path)?;
        file.write_all(new_content.as_bytes())?;

        Ok(AppendResult {
            added: to_add.len(),
            skipped: to_skip.len(),
            existing: existing_names.len(),
        })
    }

    pub fn preview_append(entries: &[A2lEntry], path: &std::path::Path) -> Result<AppendResult> {
        let content = read_file_lossy(path)?;

        let existing_names = Self::parse_existing_names(&content);

        let to_add: Vec<_> = entries
            .iter()
            .filter(|e| !existing_names.contains(&e.full_name))
            .collect();

        let to_skip = entries.len() - to_add.len();

        Ok(AppendResult {
            added: to_add.len(),
            skipped: to_skip,
            existing: existing_names.len(),
        })
    }

    /// 从 A2L 内容中删除指定的变量块。
    ///
    /// 返回删好的内容和真正删掉的块数：文件里没有的名字不算删掉
    pub fn remove_variables(content: &str, names: &[String]) -> Result<(String, usize)> {
        use std::collections::HashSet;

        let names_set: HashSet<&str> = names.iter().map(|s| s.as_str()).collect();
        let mut result = String::new();
        let lines: Vec<&str> = content.lines().collect();
        let mut removed = 0;
        let mut i = 0;

        while i < lines.len() {
            let trimmed = lines[i].trim();

            if trimmed.starts_with("/begin MEASUREMENT")
                || trimmed.starts_with("/begin CHARACTERISTIC")
            {
                let block_start = i;
                let is_measurement = trimmed.contains("MEASUREMENT");
                let end_marker = if is_measurement {
                    "/end MEASUREMENT"
                } else {
                    "/end CHARACTERISTIC"
                };

                // 找块结束
                let mut block_end = i;
                for j in i..lines.len() {
                    if lines[j].trim().starts_with(end_marker) {
                        block_end = j;
                        break;
                    }
                }

                // 获取变量名（从 /begin 行提取，标准格式：/begin MEASUREMENT name ""）
                let begin_prefix = if is_measurement {
                    "/begin MEASUREMENT"
                } else {
                    "/begin CHARACTERISTIC"
                };
                let mut var_name = "";
                if let Some(rest) = trimmed.strip_prefix(begin_prefix) {
                    var_name = rest.trim().split_whitespace().next().unwrap_or("");
                }

                if names_set.contains(var_name) {
                    removed += 1;
                    i = block_end + 1;
                    while i < lines.len() && lines[i].trim().is_empty() {
                        i += 1;
                    }
                    continue;
                } else {
                    // 保留这个块
                    for j in block_start..=block_end {
                        result.push_str(lines[j]);
                        result.push('\n');
                    }
                    i = block_end + 1;
                }
            } else {
                result.push_str(lines[i]);
                result.push('\n');
                i += 1;
            }
        }

        Ok((result, removed))
    }

    /// 修改指定变量的属性
    /// 修改单个变量；多个变量请用 modify_variables，一次扫描改完
    pub fn modify_variable(
        content: &str,
        original_name: &str,
        changes: &VariableChanges,
    ) -> Result<String> {
        Self::modify_variables(content, &[(original_name, changes)]).map(|(content, _)| content)
    }

    /// 一次扫描同时修改多个变量。逐个变量各扫一遍整个文件的做法在批量时太慢。
    ///
    /// 返回改好的内容和真正改到的变量数：文件里没有这个名字、或者它的块里没有写转换规则 /
    /// 数据类型的地方，这一条不算改到
    pub fn modify_variables(
        content: &str,
        edits: &[(&str, &VariableChanges)],
    ) -> Result<(String, usize)> {
        use std::collections::HashMap;

        let changes_by_name: HashMap<&str, &VariableChanges> = edits.iter().copied().collect();
        // 只有改数据类型时要查 RECORD_LAYOUT
        let record_layouts = if edits.iter().any(|(_, c)| c.data_type.is_some()) {
            A2lParser::parse_record_layout_types(content)
        } else {
            Vec::new()
        };
        let lines: Vec<&str> = content.lines().collect();
        let mut result = String::with_capacity(content.len() + 1024);
        let mut modified = 0;
        let mut i = 0;

        while i < lines.len() {
            let trimmed = lines[i].trim();

            if trimmed.starts_with("/begin MEASUREMENT")
                || trimmed.starts_with("/begin CHARACTERISTIC")
            {
                let block_start = i;
                let is_measurement = trimmed.contains("MEASUREMENT");
                let end_marker = if is_measurement {
                    "/end MEASUREMENT"
                } else {
                    "/end CHARACTERISTIC"
                };

                let mut block_end = i;
                for j in i..lines.len() {
                    if lines[j].trim().starts_with(end_marker) {
                        block_end = j;
                        break;
                    }
                }

                let begin_prefix = if is_measurement {
                    "/begin MEASUREMENT"
                } else {
                    "/begin CHARACTERISTIC"
                };
                let mut current_var_name = "";
                if let Some(rest) = trimmed.strip_prefix(begin_prefix) {
                    current_var_name = rest.trim().split_whitespace().next().unwrap_or("");
                }

                if let Some(changes) = changes_by_name.get(current_var_name) {
                    let (block, written) = Self::apply_changes_to_block(
                        &lines[block_start..=block_end],
                        changes,
                        is_measurement,
                        &record_layouts,
                    )?;
                    result.push_str(&block);
                    if written {
                        modified += 1;
                    }
                } else {
                    for j in block_start..=block_end {
                        result.push_str(lines[j]);
                        result.push('\n');
                    }
                }
                i = block_end + 1;
                continue;
            }

            result.push_str(lines[i]);
            result.push('\n');
            i += 1;
        }

        Ok((result, modified))
    }

    /// 修改一个变量块。
    ///
    /// 返回改好的块，以及请求的转换规则 / 数据类型是否都写进去了：观测变量这两个属性写在类型行上，
    /// 标定变量的写在定义行（VALUE / VAL_BLK）上，块里没有那一行就无处可写，调用方不把这条算作改到。
    /// 其他属性（名称、地址、BIT_MASK、字节序、SYMBOL_LINK）的处理方式和变量种类无关
    fn apply_changes_to_block(
        block_lines: &[&str],
        changes: &VariableChanges,
        is_measurement: bool,
        record_layouts: &[(String, String)],
    ) -> Result<(String, bool)> {
        let new_name = changes.name.as_deref().unwrap_or("");
        let new_address = changes.address.as_deref().unwrap_or("");
        let new_data_type = changes.data_type.as_deref().unwrap_or("");
        let new_bit_mask = changes.bit_mask.as_deref().unwrap_or("");
        let new_compu_method = changes.compu_method.as_deref().unwrap_or("");
        let new_symbol_link = changes.symbol_link.as_deref().unwrap_or("");
        let new_byte_order = changes.byte_order;

        let mut original_name = String::new();
        let mut original_address = String::new();
        let mut original_data_type = String::new();
        let mut original_compu_method = String::new();
        let mut original_symbol_link = String::new();
        let mut has_bit_mask = false;
        let mut bit_mask_indent = 0;
        let mut ecu_address_indent = 0;
        let mut has_byte_order = false;
        // 标定变量的定义行：行下标和各参数的位置
        let mut characteristic_head: Option<(usize, CharacteristicHead)> = None;

        let a2l_types = [
            "UBYTE",
            "SBYTE",
            "UWORD",
            "SWORD",
            "ULONG",
            "SLONG",
            "A_UINT64",
            "A_INT64",
            "FLOAT32_IEEE",
            "FLOAT64_IEEE",
        ];

        for (idx, line) in block_lines.iter().enumerate() {
            let trimmed = line.trim();
            let indent = line.len() - line.trim_start().len();

            if trimmed.starts_with("/begin MEASUREMENT ")
                || trimmed.starts_with("/begin CHARACTERISTIC ")
            {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 3 {
                    original_name = parts[2].to_string();
                }
            }
            if let Some(addr_pos) = trimmed
                .split_whitespace()
                .collect::<Vec<_>>()
                .iter()
                .position(|&x| x == "ECU_ADDRESS")
            {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if addr_pos + 1 < parts.len() {
                    original_address = parts[addr_pos + 1].to_string();
                    ecu_address_indent = indent;
                }
            }
            if trimmed.starts_with("BIT_MASK") {
                has_bit_mask = true;
                bit_mask_indent = indent;
            }
            if trimmed.starts_with("BYTE_ORDER") {
                has_byte_order = true;
            }
            if trimmed.starts_with("SYMBOL_LINK") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 2 {
                    original_symbol_link = parts[1].trim_matches('"').to_string();
                }
            }
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if !parts.is_empty() && a2l_types.contains(&parts[0]) {
                original_data_type = parts[0].to_string();
                if parts.len() >= 2 {
                    original_compu_method = parts[1].to_string();
                }
            }
            // 标定变量的定义行：VALUE / VAL_BLK 开头，地址、RECORD_LAYOUT、转换规则都在这一行
            if !is_measurement && characteristic_head.is_none() {
                if let Some(head) = CharacteristicHead::parse(&parts) {
                    characteristic_head = Some((idx, head));
                }
            }
        }

        let final_name = if !new_name.is_empty() {
            new_name
        } else {
            &original_name
        };
        let final_address = if !new_address.is_empty() {
            new_address
        } else {
            &original_address
        };
        let final_data_type = if !new_data_type.is_empty() {
            new_data_type
        } else {
            &original_data_type
        };
        let final_compu_method = if !new_compu_method.is_empty() {
            new_compu_method
        } else {
            &original_compu_method
        };
        let final_symbol_link = if !new_symbol_link.is_empty() {
            new_symbol_link
        } else if !original_symbol_link.is_empty() {
            &original_symbol_link
        } else {
            &original_name
        };

        // 标定变量改数据类型：定义行上写的是 RECORD_LAYOUT 的名字，要换成目标类型的布局。
        // 文件里没有这样的布局时报错，不写悬空的布局名
        let record_layout_change = match &characteristic_head {
            Some((idx, head)) if !is_measurement && !new_data_type.is_empty() => {
                let line = block_lines[*idx];
                let current = token_ranges(line)
                    .get(head.record_layout)
                    .map(|(start, end)| &line[*start..*end]);
                Some(
                    Self::record_layout_for_change(new_data_type, current, record_layouts)
                        .with_context(|| {
                            format!(
                                "标定变量 {} 改不了数据类型：文件里没有 FNC_VALUES 是 {} 的 RECORD_LAYOUT",
                                original_name, new_data_type
                            )
                        })?,
                )
            }
            _ => None,
        };

        // 标定变量的定义行：转换规则、RECORD_LAYOUT 各换各的那个词，行里别的字符（空格、上下限）不动。
        // 从后往前换，前面那个词的位置不受影响
        let definition_line = characteristic_head.map(|(idx, head)| {
            let original = block_lines[idx];
            let ranges = token_ranges(original);
            let mut line = original.to_string();
            let mut replace = |token: usize, value: &str| {
                if let Some(&(start, end)) = ranges.get(token) {
                    line.replace_range(start..end, value);
                }
            };
            if !new_compu_method.is_empty() {
                replace(head.compu_method, final_compu_method);
            }
            if let Some(RecordLayoutChange::Replace(layout)) = &record_layout_change {
                replace(head.record_layout, layout);
            }
            (idx, line)
        });

        let begin_re = Regex::new(r"^(\s*/begin\s+(?:MEASUREMENT|CHARACTERISTIC)\s+)\S+")?;
        let ecu_addr_re = Regex::new(r"^(\s*ECU_ADDRESS\s+)(0x[0-9a-fA-F]+)")?;
        let value_addr_re =
            Regex::new(r"^(\s*(?:VALUE|VAL_BLK)\s+)(0x[0-9a-fA-F]+)(\s+.*)$")?;
        let link_map_addr_re = Regex::new(r#"^(.*LINK_MAP\s+"[^"]+"\s+)(0x[0-9a-fA-F]+)(.*)$"#)?;
        let data_type_re = Regex::new(&format!(
            "^(\\s*)({})(\\s+)(\\S+)(\\s+.*)$",
            original_data_type
        ))?;
        let bit_mask_re = Regex::new(r"^(\s*BIT_MASK\s+)(0x[0-9a-fA-F]+)")?;
        let symbol_link_re = Regex::new(r#"^(\s*SYMBOL_LINK\s+")([^"]+)("\s+\d+\s*)$"#)?;
        let byte_order_re = Regex::new(r"^(\s*BYTE_ORDER\s+)(\S+)")?;

        let mut result = String::new();
        let mut bit_mask_inserted = false;

        // BYTE_ORDER：已有的行只换值；没有的行按标准里可选关键字的先后插入
        let byte_order_line = new_byte_order.map(|e| {
            let indent = block_lines
                .get(1)
                .map(|line| Self::line_indent(line))
                .unwrap_or(4);
            format!(
                "{}BYTE_ORDER {}\n",
                " ".repeat(indent),
                e.byte_order_keyword()
            )
        });
        let byte_order_insert_at = Self::byte_order_insert_index(block_lines);

        for (idx, original_line) in block_lines.iter().enumerate() {
            // 标定变量的定义行已经在上面按词换好；地址等的替换接着在这一行上做
            let line: &str = match &definition_line {
                Some((head_idx, edited)) if *head_idx == idx => edited,
                _ => original_line,
            };
            if let Some(new_line) = &byte_order_line {
                if !has_byte_order && byte_order_insert_at == idx {
                    result.push_str(new_line);
                }
            }

            if !new_name.is_empty() {
                if let Some(caps) = begin_re.captures(line) {
                    let mut modified_line = format!("{}{}", &caps[1], final_name);
                    if let Some(rest_start) =
                        line.find(&original_name).map(|p| p + original_name.len())
                    {
                        if rest_start < line.len() {
                            modified_line.push_str(&line[rest_start..]);
                        }
                    }
                    modified_line.push('\n');
                    result.push_str(&modified_line);
                    continue;
                }
            }

            if !new_bit_mask.is_empty() && !has_bit_mask && !bit_mask_inserted {
                if ecu_addr_re.is_match(line) {
                    let indent = if bit_mask_indent > 0 {
                        bit_mask_indent
                    } else {
                        line.len() - line.trim_start().len()
                    };
                    result.push_str(&format!(
                        "{}BIT_MASK {}\n",
                        " ".repeat(indent),
                        new_bit_mask
                    ));
                    bit_mask_inserted = true;
                }
            }

            if !new_address.is_empty() {
                if let Some(caps) = ecu_addr_re.captures(line) {
                    result.push_str(&format!("{}{}\n", &caps[1], final_address));
                    continue;
                }

                if let Some(caps) = value_addr_re.captures(line) {
                    result.push_str(&format!("{}{}{}\n", &caps[1], final_address, &caps[3]));
                    continue;
                }

                if let Some(caps) = link_map_addr_re.captures(line) {
                    result.push_str(&format!("{}{}{}\n", &caps[1], final_address, &caps[3]));
                    continue;
                }
            }

            // 类型行（以数据类型开头的那一行）只有观测变量才有：标定变量的类型和规则在定义行上，
            // 上面已经按词换过
            if is_measurement && !new_data_type.is_empty() && !original_data_type.is_empty() {
                if let Some(caps) = data_type_re.captures(line) {
                    result.push_str(&format!(
                        "{}{}{}{}{}\n",
                        &caps[1], final_data_type, &caps[3], final_compu_method, &caps[5]
                    ));
                    continue;
                }
            }

            if is_measurement
                && !new_compu_method.is_empty()
                && !original_data_type.is_empty()
                && new_data_type.is_empty()
            {
                if let Some(caps) = data_type_re.captures(line) {
                    result.push_str(&format!(
                        "{}{}{}{}{}\n",
                        &caps[1], &caps[2], &caps[3], final_compu_method, &caps[5]
                    ));
                    continue;
                }
            }

            if !new_bit_mask.is_empty() && has_bit_mask {
                if let Some(caps) = bit_mask_re.captures(line) {
                    result.push_str(&format!("{}{}\n", &caps[1], new_bit_mask));
                    continue;
                }
            }

            if let Some(e) = new_byte_order {
                if has_byte_order {
                    if let Some(caps) = byte_order_re.captures(line) {
                        result.push_str(&format!(
                            "{}{}\n",
                            &caps[1],
                            e.byte_order_keyword()
                        ));
                        continue;
                    }
                }
            }

            if !new_symbol_link.is_empty() || !new_name.is_empty() {
                if let Some(caps) = symbol_link_re.captures(line) {
                    result.push_str(&format!(
                        "{}{}{}{}\n",
                        &caps[1], final_symbol_link, &caps[3], ""
                    ));
                    continue;
                }
            }

            result.push_str(line);
            result.push('\n');
        }

        if !new_bit_mask.is_empty() && !has_bit_mask && !bit_mask_inserted {
            let indent = if ecu_address_indent > 0 {
                ecu_address_indent
            } else {
                4
            };
            result.push_str(&format!(
                "{}BIT_MASK {}\n",
                " ".repeat(indent),
                new_bit_mask
            ));
        }

        // 块里找不到 /end 行时插入位置落在块外，补在最后
        if let Some(new_line) = &byte_order_line {
            if !has_byte_order && byte_order_insert_at >= block_lines.len() {
                result.push_str(new_line);
            }
        }

        // 请求的转换规则 / 数据类型有没有地方写：观测变量写在类型行上，标定变量写在定义行上
        let conversion_written = if new_compu_method.is_empty() && new_data_type.is_empty() {
            true
        } else if is_measurement {
            !original_data_type.is_empty()
        } else {
            characteristic_head.is_some()
        };

        Ok((result, conversion_written))
    }

    fn line_indent(line: &str) -> usize {
        line.len() - line.trim_start().len()
    }

    /// BYTE_ORDER 该插在变量块的哪一行（下标）：按标准里可选关键字的先后，
    /// 排在它前面的关键字（FORMAT 等）之后；一个都没有时排到后面的关键字（BIT_MASK 等）之前；
    /// 再没有就紧挨 /end 之前
    fn byte_order_insert_index(block_lines: &[&str]) -> usize {
        const BEFORE: &[&str] = &[
            "VALUE",
            "DESCRIPTION",
            "ECU_ADDRESS",
            "ECU_ADDRESS_EXTENSION",
            "FORMAT",
            "ADDRESS_TYPE",
        ];
        const AFTER: &[&str] = &[
            "REF_MEMORY_SEGMENT",
            "BIT_MASK",
            "DISPLAY_IDENTIFIER",
            "RECORD_LAYOUT",
            "MAX_DIFF",
            "DEPOSIT",
            "FUNCTION_LIST",
            "SYMBOL_LINK",
            "IF_DATA",
        ];
        // 子块（如 IF_DATA）看 /begin 后面的名字
        fn keyword(line: &str) -> &str {
            let mut tokens = line.split_whitespace();
            match tokens.next() {
                Some("/begin") => tokens.next().unwrap_or(""),
                first => first.unwrap_or(""),
            }
        }

        // 只看 /begin 行和 /end 行之间的内容
        let body = block_lines.get(1..).unwrap_or(&[]);
        let body = match body.last() {
            Some(last) if last.trim_start().starts_with("/end") => &body[..body.len() - 1],
            _ => body,
        };

        if let Some(i) = body
            .iter()
            .rposition(|line| BEFORE.contains(&keyword(line)))
        {
            return 1 + i + 1;
        }
        if let Some(i) = body
            .iter()
            .position(|line| AFTER.contains(&keyword(line)))
        {
            return 1 + i;
        }
        1 + body.len()
    }

    pub fn apply_changes(
        content: &str,
        edits: &[VariableEdit],
        endianness: Endianness,
    ) -> Result<(String, SaveResult)> {
        use std::collections::HashMap;

        let mut result = content.to_string();
        let mut save_result = SaveResult {
            modified: 0,
            deleted: 0,
            added: 0,
            skipped: 0,
        };

        let existing_names = Self::parse_existing_names(content);
        let record_layouts = Self::parse_record_layout_names(content);

        let existing_compu_methods = A2lParser::parse_compu_methods(content);
        // 仅在 LINEAR 类型内按值去重，避免误挂到文字表/插值表；单位参与去重键
        let mut compu_method_map: HashMap<String, String> = existing_compu_methods
            .iter()
            .filter(|m| m.conversion_type == CompuMethodType::LINEAR)
            .map(|m| {
                let key = format!("{:.10}_{:.10}_{}", m.f, m.offset, m.unit);
                (key, m.name.clone())
            })
            .collect();

        let mut new_compu_methods_to_add: Vec<(String, f64, f64, String)> = Vec::new();

        let mut modified_edits: Vec<VariableEdit> = Vec::new();
        for edit in edits {
            let mut modified_edit = edit.clone();
            if let Some(ref changes) = edit.changes {
                if let (Some(f), Some(offset)) = (changes.f, changes.offset) {
                    let unit = changes.unit.clone().unwrap_or_default();
                    let key = format!("{:.10}_{:.10}_{}", f, offset, unit);
                let compu_name = if let Some(existing_name) = compu_method_map.get(&key) {
                    existing_name.clone()
                } else {
                    let new_name = Self::generate_compu_method_name(f, offset, &unit);
                    compu_method_map.insert(key, new_name.clone());
                    new_compu_methods_to_add.push((new_name.clone(), f, offset, unit));
                    new_name
                };
                    modified_edit.changes = Some(VariableChanges {
                        compu_method: Some(compu_name),
                        ..changes.clone()
                    });
                }
            }
            modified_edits.push(modified_edit);
        }

        for (name, f, offset, unit) in &new_compu_methods_to_add {
            let block = Self::generate_compu_method_block(name, *f, *offset, unit);
            // 插到最后一个 /end COMPU_METHOD 行之后；不能落在行首，否则会拼进上一个块内部
            let insert_pos = result
                .rfind("/end COMPU_METHOD")
                .map(|pos| Self::line_end_after_pos(&result, pos))
                .or_else(|| result.find("/begin MEASUREMENT"))
                .or_else(|| result.find("/begin CHARACTERISTIC"))
                .or_else(|| result.rfind("/end MODULE"))
                .unwrap_or(result.len());

            result = format!(
                "{}{}{}",
                &result[..insert_pos],
                block,
                &result[insert_pos..]
            );
        }

        // 修改和删除各自合并成一次扫描（逐个处理在批量时太慢）；新增仍是逐个插入
        let modifies: Vec<(&str, &VariableChanges)> = modified_edits
            .iter()
            .filter(|e| e.action == "modify")
            .filter_map(|e| e.changes.as_ref().map(|c| (e.original_name.as_str(), c)))
            .collect();
        // 改到的数量只数真正改到的：文件里没有这个名字、或者块里没有写规则 / 类型的地方，进 skipped
        if !modifies.is_empty() {
            let (updated, modified) = Self::modify_variables(&result, &modifies)?;
            result = updated;
            save_result.modified += modified;
            save_result.skipped += modifies.len() - modified;
        }

        let deletes: Vec<String> = modified_edits
            .iter()
            .filter(|e| e.action == "delete")
            .map(|e| e.original_name.clone())
            .collect();
        if !deletes.is_empty() {
            let (updated, deleted) = Self::remove_variables(&result, &deletes)?;
            result = updated;
            save_result.deleted += deleted;
            save_result.skipped += deletes.len() - deleted;
        }

        for edit in &modified_edits {
            match edit.action.as_str() {
                // 修改和删除已在前面批量处理
                "modify" | "delete" => {}
                "add" => {
                    if let Some(ref entry_info) = edit.entry {
                        if existing_names.contains(&entry_info.full_name) {
                            save_result.skipped += 1;
                        } else {
                            let entry = A2lEntry {
                                full_name: entry_info.full_name.clone(),
                                address: entry_info.address,
                                size: entry_info.size,
                                a2l_type: entry_info.a2l_type.clone(),
                                type_name: entry_info.type_name.clone(),
                                bit_offset: entry_info.bit_offset,
                                bit_size: entry_info.bit_size,
                                bit_offset_is_absolute: false,
                                array_index: None,
                                symbol_link_name: entry_info.symbol_link.clone(),
                                symbol_link_offset: entry_info.symbol_link.as_ref().and_then(|s| {
                                    s.split_whitespace()
                                        .last()
                                        .and_then(|n| n.parse::<u64>().ok())
                                }),
                            };
                            let kind = match edit.export_mode.as_deref() {
                                Some("characteristic") => ExportKind::Characteristic,
                                _ => ExportKind::Measurement,
                            };
                            let compu_method = edit
                                .changes
                                .as_ref()
                                .and_then(|c| c.compu_method.as_deref());
                            let block = match kind {
                                ExportKind::Measurement => {
                                    Self::generate_measurement_block_with_compu(
                                        &entry,
                                        compu_method,
                                        endianness,
                                    )
                                }
                                ExportKind::Characteristic => {
                                    let record_layout = Self::get_record_layout_for_content(
                                        &entry.a2l_type,
                                        &record_layouts,
                                    );
                                    Self::generate_characteristic_block_with_record_layout(
                                        &entry,
                                        compu_method,
                                        endianness,
                                        &record_layout,
                                    )
                                }
                            };
                            let actual_insert_pos = Self::variable_insert_pos(&result)?;

                            result = format!(
                                "{}{}{}",
                                &result[..actual_insert_pos],
                                block,
                                &result[actual_insert_pos..]
                            );
                            save_result.added += 1;
                        }
                    }
                }
                _ => {}
            }
        }

        Ok((result, save_result))
    }
}

pub struct A2lParser;

impl A2lParser {
    pub fn parse_measurement_names(content: &str) -> Vec<String> {
        let mut names = Vec::new();

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("/begin MEASUREMENT") {
                if let Some(next_line) = content.lines().skip_while(|l| l.trim() != trimmed).nth(1)
                {
                    let parts: Vec<&str> = next_line.trim().split_whitespace().collect();
                    if !parts.is_empty() {
                        names.push(parts[0].to_string());
                    }
                }
            }
        }

        names
    }

    /// 解析 A2L 文件中所有 MEASUREMENT 和 CHARACTERISTIC 变量
    pub fn parse_all_variables(content: &str) -> Vec<A2lVariable> {
        Self::parse_a2l(content).variables
    }

    /// 一次解析：变量和转换规则，并补全每个变量引用的规则信息
    pub fn parse_a2l(content: &str) -> ParsedA2l {
        let scan = Self::scan_compu_methods(content);
        // 每个标定变量都要按布局名查一次类型，先做成查得快的表
        let record_layouts = Self::parse_record_layout_types(content);
        let layout_types: HashMap<&str, &str> = record_layouts
            .iter()
            .map(|(layout, data_type)| (layout.as_str(), data_type.as_str()))
            .collect();
        let mut variables = Self::parse_variable_blocks(content, &layout_types);
        Self::resolve_compu_info(&scan, &mut variables);
        ParsedA2l {
            variables,
            compu_methods: scan.methods,
            tab_ref_pairs: scan.tab_ref_pairs,
            byte_order_default: Self::parse_byte_order_default(content),
        }
    }

    /// 文件里的 RECORD_LAYOUT 和它 FNC_VALUES 的数据类型，按文件里的先后；同名布局重复定义时以第一个为准。
    ///
    /// 标定变量的数据类型不在自己的块里：定义行上写的是布局名，类型要到布局的 FNC_VALUES 上查。
    /// 布局块只有几十个，直接找每一个 `/begin RECORD_LAYOUT`，不逐行扫整个文件
    pub fn parse_record_layout_types(content: &str) -> Vec<(String, String)> {
        const BEGIN: &str = "/begin RECORD_LAYOUT";
        const END: &str = "/end RECORD_LAYOUT";

        let mut layouts: Vec<(String, String)> = Vec::new();
        let mut search_from = 0;
        while let Some(found) = content[search_from..].find(BEGIN) {
            let after_keyword = search_from + found + BEGIN.len();
            search_from = after_keyword;
            // 关键字后面必须是空白，否则是别的关键字（比如 RECORD_LAYOUT_XXX）
            let rest = &content[after_keyword..];
            if !rest.starts_with(|c: char| c.is_whitespace()) {
                continue;
            }
            // 名字在 /begin 行上
            let line_end = after_keyword + rest.find('\n').unwrap_or(rest.len());
            let Some(name) = content[after_keyword..line_end].split_whitespace().next() else {
                continue;
            };
            // 数值类型是块里第一条 FNC_VALUES，要独占一行的行首
            let block_end = content[line_end..]
                .find(END)
                .map(|at| line_end + at)
                .unwrap_or(content.len());
            let body = &content[line_end..block_end];
            let first_fn_values = body.match_indices("FNC_VALUES").find(|(at, _)| {
                body[..*at].rsplit('\n').next().unwrap_or("").trim().is_empty()
            });
            if let Some(data_type) = first_fn_values
                .and_then(|(at, _)| body[at..].split_whitespace().nth(2))
            {
                if !layouts.iter().any(|(layout, _)| layout == name) {
                    layouts.push((name.to_string(), data_type.to_string()));
                }
            }
            search_from = block_end;
        }
        layouts
    }

    /// A2L 模块级声明的默认字节序：MOD_COMMON 里的 BYTE_ORDER；没声明或认不出为 None。
    /// 多个模块时取第一个声明了的
    fn parse_byte_order_default(content: &str) -> Option<Endianness> {
        let mut in_mod_common = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("/begin MOD_COMMON") {
                in_mod_common = true;
                continue;
            }
            if trimmed.starts_with("/end MOD_COMMON") {
                in_mod_common = false;
                continue;
            }
            if !in_mod_common {
                continue;
            }
            let mut tokens = trimmed.split_whitespace();
            if tokens.next() == Some("BYTE_ORDER") {
                if let Some(endianness) = tokens.next().and_then(Endianness::from_byte_order_keyword) {
                    return Some(endianness);
                }
            }
        }
        None
    }

    /// 根据文件中实际定义的 COMPU_METHOD 块补充转换类型、系数与单位，
    /// 覆盖仅按 CM 名字解码的回显（外部工具命名的转换也能读出系数）
    fn resolve_compu_info(scan: &CompuScan, variables: &mut [A2lVariable]) {
        use std::collections::HashMap;

        let methods: HashMap<&str, &CompuMethod> = scan
            .methods
            .iter()
            .map(|m| (m.name.as_str(), m))
            .collect();

        for var in variables.iter_mut() {
            let cm_name = match var.compu_method.as_deref() {
                Some(n) if n != "NO_COMPU_METHOD" => n,
                _ => continue,
            };
            let Some(m) = methods.get(cm_name) else {
                if let Some(keyword) = scan.unsupported.get(cm_name) {
                    // 不支持的类型：记下类型关键字，前端据此只读保护
                    var.compu_type = Some(keyword.clone());
                } else if var.f.is_some() {
                    // 引用未定义：名字以 CM_F 开头的按线性系数解码结果处理
                    var.compu_type = Some("LINEAR".to_string());
                }
                continue;
            };
            var.compu_type = Some(m.conversion_type.to_string());
            match m.conversion_type {
                CompuMethodType::LINEAR => {
                    var.f = Some(m.f);
                    var.offset = Some(m.offset);
                    if !m.unit.is_empty() {
                        var.unit = Some(m.unit.clone());
                    }
                }
                CompuMethodType::TAB_VERB | CompuMethodType::TAB_INTP => {
                    // 引用式的表，项数在别处的表块里；内联的表直接数自己的
                    let pairs = scan
                        .tab_ref_pairs
                        .get(&m.name)
                        .copied()
                        .unwrap_or_else(|| m.pair_count());
                    var.compu_pair_count = Some(pairs);
                }
                CompuMethodType::IDENTICAL => {}
            }
        }
    }
    /// `layout_types`：RECORD_LAYOUT 名字 → FNC_VALUES 的数据类型
    fn parse_variable_blocks(
        content: &str,
        layout_types: &HashMap<&str, &str>,
    ) -> Vec<A2lVariable> {
        let mut variables = Vec::new();
        let mut in_measurement = false;
        let mut in_characteristic = false;
        let mut current_block_lines = Vec::new();

        for line in content.lines() {
            let trimmed = line.trim();

            if trimmed.starts_with("/begin MEASUREMENT") {
                in_measurement = true;
                in_characteristic = false;
                current_block_lines.clear();
                current_block_lines.push(trimmed);
                continue;
            }

            if trimmed.starts_with("/begin CHARACTERISTIC") {
                in_characteristic = true;
                in_measurement = false;
                current_block_lines.clear();
                current_block_lines.push(trimmed);
                continue;
            }

            if trimmed.starts_with("/end MEASUREMENT") {
                if in_measurement {
                    variables.push(Self::parse_variable_block(
                        &current_block_lines,
                        "MEASUREMENT",
                        layout_types,
                    ));
                }
                in_measurement = false;
                current_block_lines.clear();
                continue;
            }

            if trimmed.starts_with("/end CHARACTERISTIC") {
                if in_characteristic {
                    variables.push(Self::parse_variable_block(
                        &current_block_lines,
                        "CHARACTERISTIC",
                        layout_types,
                    ));
                }
                in_characteristic = false;
                current_block_lines.clear();
                continue;
            }

            if in_measurement || in_characteristic {
                current_block_lines.push(trimmed);
            }
        }

        variables
    }

    fn parse_variable_block(
        block_lines: &[&str],
        block_type: &str,
        layout_types: &HashMap<&str, &str>,
    ) -> A2lVariable {
        let mut name = String::new();
        let mut address = None;
        let mut data_type = String::new();
        let mut bit_mask = None;
        let mut compu_method = None;
        let mut symbol_link = None;
        let mut byte_order = None;
        let mut found_first_name = false;
        let a2l_types = A2L_DATA_TYPES;

        for line in block_lines {
            let trimmed = line.trim();

            if trimmed.is_empty() {
                continue;
            }

            if trimmed.starts_with("/begin MEASUREMENT ")
                || trimmed.starts_with("/begin CHARACTERISTIC ")
            {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 3 {
                    let candidate = parts[2];
                    if !candidate.parse::<f64>().is_ok() && !a2l_types.contains(&candidate) {
                        name = candidate.to_string();
                        found_first_name = true;
                    }
                }
                continue;
            }

            if trimmed.starts_with('/') {
                continue;
            }

            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }

            if !found_first_name {
                if !parts[0].parse::<f64>().is_ok() && !a2l_types.contains(&parts[0]) {
                    name = parts[0].to_string();
                    found_first_name = true;
                }
            }

            if parts.len() >= 2 {
                let possible_type = parts[0];
                if a2l_types.contains(&possible_type) {
                    data_type = possible_type.to_string();
                    if parts.len() >= 3 && parts[1] != "0" && !parts[1].starts_with("0x") {
                        compu_method = Some(parts[1].to_string());
                    }
                }
            }

            if let Some(addr_pos) = parts.iter().position(|&x| x == "ECU_ADDRESS") {
                if addr_pos + 1 < parts.len() {
                    address = Some(parts[addr_pos + 1].to_string());
                }
            }

            // 标定变量：地址、RECORD_LAYOUT、转换规则都写在定义行上（VALUE / VAL_BLK 开头），
            // 下标和改写共用 CharacteristicHead。数据类型不在这行上，要到 RECORD_LAYOUT 的
            // FNC_VALUES 里查；布局没定义时留空
            if block_type == "CHARACTERISTIC" {
                if let Some(head) = CharacteristicHead::parse(&parts) {
                    address = parts.get(head.address).map(|s| s.to_string());
                    compu_method = parts.get(head.compu_method).map(|s| s.to_string());
                    // 类型不是认识的 A2L 关键字时同样留空
                    if let Some(found) = parts
                        .get(head.record_layout)
                        .and_then(|layout| layout_types.get(layout))
                        .filter(|data_type| A2L_DATA_TYPES.contains(data_type))
                    {
                        data_type = found.to_string();
                    }
                }
            }

            if let Some(mask_pos) = parts.iter().position(|&x| x == "BIT_MASK") {
                if mask_pos + 1 < parts.len() {
                    bit_mask = Some(parts[mask_pos + 1].to_string());
                }
            }

            if let Some(order_pos) = parts.iter().position(|&x| x == "BYTE_ORDER") {
                if let Some(keyword) = parts.get(order_pos + 1) {
                    byte_order = Endianness::from_byte_order_keyword(keyword);
                }
            }

            if let Some(link_pos) = parts.iter().position(|&x| x == "SYMBOL_LINK") {
                if link_pos + 1 < parts.len() {
                    symbol_link = Some(parts[link_pos + 1].trim_matches('"').to_string());
                }
            }
        }

        let (f, offset, unit) = if let Some(ref cm) = compu_method {
            if cm != "NO_COMPU_METHOD" {
                Self::parse_compu_method_coeffs(cm)
            } else {
                (None, None, None)
            }
        } else {
            (None, None, None)
        };

        A2lVariable {
            name,
            address,
            var_type: block_type.to_string(),
            data_type,
            bit_mask,
            compu_method,
            symbol_link,
            f,
            offset,
            unit,
            compu_type: None,
            compu_pair_count: None,
            byte_order,
        }
    }

    pub fn parse_compu_methods(content: &str) -> Vec<CompuMethod> {
        Self::scan_compu_methods(content).methods
    }

    /// 一次扫描全部 COMPU_METHOD 块，连同不支持的规则和引用式的表块一起收集
    fn scan_compu_methods(content: &str) -> CompuScan {
        let mut scan = CompuScan::default();
        // (规则名, 引用的表名)：表块可能写在规则后面，扫描完再解析项数
        let mut tab_refs: Vec<(String, String)> = Vec::new();
        // 表块（COMPU_VTAB / COMPU_TAB）：表名 → 项数
        let mut tables: HashMap<String, usize> = HashMap::new();

        let mut method_lines: Vec<&str> = Vec::new();
        let mut in_method = false;
        // 正在读的表块：(表名, 头部声明的项数, 实际数出的项数)
        let mut table: Option<(String, Option<usize>, usize)> = None;

        for line in content.lines() {
            let trimmed = line.trim();

            if trimmed.starts_with("/begin COMPU_METHOD") {
                in_method = true;
                method_lines.clear();
                method_lines.push(trimmed);
                continue;
            }

            if trimmed.starts_with("/end COMPU_METHOD") {
                if in_method && !method_lines.is_empty() {
                    Self::collect_compu_method(&method_lines, &mut scan, &mut tab_refs);
                }
                in_method = false;
                method_lines.clear();
                continue;
            }

            if in_method {
                method_lines.push(trimmed);
                continue;
            }

            if trimmed.starts_with("/begin COMPU_VTAB") || trimmed.starts_with("/begin COMPU_TAB")
            {
                // 头部：/begin 关键字 名字 描述 类型 项数
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                let name = parts.get(2).copied().unwrap_or_default().to_string();
                let declared = parts.get(5).and_then(|p| p.parse::<usize>().ok());
                table = Some((name, declared, 0));
                continue;
            }

            if trimmed.starts_with("/end COMPU_VTAB") || trimmed.starts_with("/end COMPU_TAB") {
                if let Some((name, declared, counted)) = table.take() {
                    // 以头部声明的项数为准，头部读不出来时用数出来的
                    tables.insert(name, declared.unwrap_or(counted));
                }
                continue;
            }

            if let Some((_, _, counted)) = table.as_mut() {
                let is_pair = trimmed
                    .split_whitespace()
                    .next()
                    .map(|t| t.parse::<f64>().is_ok())
                    .unwrap_or(false);
                if is_pair {
                    *counted += 1;
                }
            }
        }

        for (method_name, table_name) in tab_refs {
            if let Some(pairs) = tables.get(&table_name) {
                scan.tab_ref_pairs.insert(method_name, *pairs);
            }
        }
        scan
    }

    /// 解析一个规则块：受支持的进 methods，不支持的只记下名字和类型关键字
    fn collect_compu_method(
        block_lines: &[&str],
        scan: &mut CompuScan,
        tab_refs: &mut Vec<(String, String)>,
    ) {
        let (name, _) = Self::compu_method_header(block_lines);
        if name.is_empty() || name == "NO_COMPU_METHOD" {
            return;
        }
        let keyword = Self::compu_method_type_keyword(block_lines);
        match Self::parse_compu_method_block(block_lines) {
            Some(method) => {
                if let Some(target) = Self::compu_tab_ref(block_lines) {
                    tab_refs.push((method.name.clone(), target));
                }
                scan.methods.push(method);
            }
            None => {
                let keyword = if keyword.is_empty() {
                    "UNKNOWN"
                } else {
                    keyword.as_str()
                };
                scan.unsupported.insert(name, keyword.to_string());
            }
        }
    }

    /// 规则块引用的表名（COMPU_TAB_REF xxx）；没有则为 None
    fn compu_tab_ref(block_lines: &[&str]) -> Option<String> {
        block_lines
            .iter()
            .skip(1)
            .find(|l| l.starts_with("COMPU_TAB_REF"))
            .and_then(|l| l.split_whitespace().nth(1).map(|t| t.to_string()))
    }

    /// 规则块的名字和描述：名字在 /begin 行上，或另起一行（本工具生成的写法）
    fn compu_method_header(block_lines: &[&str]) -> (String, String) {
        if let Some(begin) = block_lines.first() {
            let mut parts = begin.splitn(3, char::is_whitespace);
            if let (Some(_), Some(_), Some(rest)) = (parts.next(), parts.next(), parts.next()) {
                let tokens = Self::split_tokens(rest);
                if let Some(name) = tokens.first() {
                    return (name.clone(), Self::quoted_text(tokens.get(1)));
                }
            }
        }
        for line in block_lines.iter().skip(1) {
            let tokens = Self::split_tokens(line);
            if tokens.is_empty() {
                continue;
            }
            return (tokens[0].clone(), Self::quoted_text(tokens.get(1)));
        }
        (String::new(), String::new())
    }

    /// 带引号的词去掉引号；没有则为空
    fn quoted_text(token: Option<&String>) -> String {
        token
            .map(|t| t.trim_matches('"').to_string())
            .unwrap_or_default()
    }

    /// 按空白切分，引号内的内容算一个词（保留引号）
    fn split_tokens(s: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut current = String::new();
        let mut in_quotes = false;
        for ch in s.chars() {
            if ch == '"' {
                current.push(ch);
                in_quotes = !in_quotes;
            } else if ch.is_whitespace() && !in_quotes {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            } else {
                current.push(ch);
            }
        }
        if !current.is_empty() {
            tokens.push(current);
        }
        tokens
    }

    /// 规则块的类型关键字（LINEAR / TAB_VERB / FORM 等）；没有可识别的则为空
    fn compu_method_type_keyword(block_lines: &[&str]) -> String {
        const KEYWORDS: &[&str] = &[
            "LINEAR",
            "TAB_INTP",
            "TAB_NOINTP",
            "TAB_VERB",
            "IDENTICAL",
            "RAT_FUNC",
            "FORM",
            "SCALE_LINEAR",
            "COMPU_VTAB",
            "COMPU_VTAB_RANGE",
        ];
        for line in block_lines.iter().skip(1) {
            if let Some(first) = line.split_whitespace().next() {
                if KEYWORDS.contains(&first) {
                    return first.to_string();
                }
            }
        }
        String::new()
    }

    fn parse_compu_method_block(block_lines: &[&str]) -> Option<CompuMethod> {
        let (name, mut description) = Self::compu_method_header(block_lines);
        let conversion_type_str = Self::compu_method_type_keyword(block_lines);
        if name.is_empty() || name == "NO_COMPU_METHOD" {
            return None;
        }

        let conversion_type = match conversion_type_str.as_str() {
            "LINEAR" => CompuMethodType::LINEAR,
            "TAB_VERB" => CompuMethodType::TAB_VERB,
            "TAB_INTP" => CompuMethodType::TAB_INTP,
            "IDENTICAL" => CompuMethodType::IDENTICAL,
            // 其他类型（FORM / RAT_FUNC 等）不支持，不能当成 LINEAR；由调用方记为只读
            _ => return None,
        };

        let mut unit = String::new();
        let mut f = 1.0;
        let mut offset = 0.0;
        let mut verb_pairs: Vec<TabVerbPair> = Vec::new();
        let mut default_value = String::new();
        let mut intp_pairs: Vec<TabIntpPair> = Vec::new();

        for line in block_lines.iter().skip(1) {
            let trimmed = line.trim();

            if trimmed.starts_with("COEFFS") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 3 {
                    f = parts[1].parse().unwrap_or(1.0);
                    offset = parts[2].parse().unwrap_or(0.0);
                }
                continue;
            }

            if trimmed.starts_with("LINEAR")
                || trimmed.starts_with("TAB_VERB")
                || trimmed.starts_with("TAB_INTP")
                || trimmed.starts_with("IDENTICAL")
            {
                // 类型行：类型 "格式" "单位" ["说明"]
                let tokens = Self::split_tokens(trimmed);
                if tokens.len() >= 3 {
                    unit = Self::quoted_text(tokens.get(2));
                }
                continue;
            }

            if trimmed.starts_with("COMPU_TAB_REF") {
                // 引用别处的表块，这里没有表项
                continue;
            }

            if trimmed.starts_with("DEFAULT_VALUE") {
                let parts: Vec<&str> = trimmed.splitn(2, ' ').collect();
                if parts.len() >= 2 {
                    default_value = parts[1].trim().trim_matches('"').to_string();
                }
                continue;
            }

            if trimmed.starts_with("COMPU_VTAB") {
                let rest = trimmed.trim_start_matches("COMPU_VTAB");
                verb_pairs = Self::parse_verb_pairs(rest);
                continue;
            }

            if trimmed.starts_with("COMPU_TAB") {
                let rest = trimmed.trim_start_matches("COMPU_TAB");
                intp_pairs = Self::parse_intp_pairs_from_block(rest);
                continue;
            }
        }

        if description.is_empty() && conversion_type == CompuMethodType::LINEAR {
            description = format!("y = {} * x + {}", f, offset);
        }

        Some(CompuMethod {
            name,
            conversion_type,
            unit,
            description,
            f,
            offset,
            verb_pairs,
            default_value,
            intp_pairs,
        })
    }
    fn parse_verb_pairs(rest: &str) -> Vec<TabVerbPair> {
        let mut pairs = Vec::new();
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let mut i = 0;
        while i + 1 < tokens.len() {
            if let Ok(in_val) = tokens[i].parse::<f64>() {
                let verbal = tokens[i + 1].trim_matches('"').to_string();
                pairs.push(TabVerbPair { in_val, verbal });
                i += 2;
            } else {
                i += 1;
            }
        }
        pairs
    }

    fn parse_intp_pairs_from_block(rest: &str) -> Vec<TabIntpPair> {
        let mut pairs = Vec::new();
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let mut i = 0;
        if tokens.len() >= 2 {
            if let Ok(num_pairs) = tokens[0].parse::<usize>() {
                let _ = tokens[1].parse::<usize>();
                i = 2;
                while i + 1 < tokens.len() && pairs.len() < num_pairs {
                    if let Ok(in_val) = tokens[i].parse::<f64>() {
                        if let Ok(out_val) = tokens[i + 1].parse::<f64>() {
                            pairs.push(TabIntpPair { in_val, out_val });
                            i += 2;
                            continue;
                        }
                    }
                    i += 1;
                }
            }
        }
        while i + 1 < tokens.len() {
            if let Ok(in_val) = tokens[i].parse::<f64>() {
                if let Ok(out_val) = tokens[i + 1].parse::<f64>() {
                    pairs.push(TabIntpPair { in_val, out_val });
                    i += 2;
                    continue;
                }
            }
            i += 1;
        }
        pairs
    }

    fn parse_compu_method_coeffs(method_name: &str) -> (Option<f64>, Option<f64>, Option<String>) {
        if method_name == "NO_COMPU_METHOD" || !method_name.starts_with("CM_F") {
            return (None, None, None);
        }

        let rest = method_name.strip_prefix("CM_F").unwrap_or("");
        let parts: Vec<&str> = rest.split('_').collect();

        if parts.len() >= 2 {
            let f_str = parts[0].replace('_', ".");
            let f = f_str.parse::<f64>().ok();

            let offset_part = parts[1..].join("_");
            let offset_str = if offset_part.starts_with('N') {
                format!("-{}", offset_part[1..].replace('_', "."))
            } else if offset_part.starts_with('O') {
                offset_part[1..].replace('_', ".")
            } else {
                offset_part.replace('_', ".")
            };
            let offset = offset_str.parse::<f64>().ok();

            (f, offset, None)
        } else {
            (None, None, None)
        }
    }

    pub fn generate_compu_method_block_generic(method: &CompuMethod) -> String {
        let display_unit = if method.unit.is_empty() { "" } else { method.unit.as_str() };
        let format_str = A2lGenerator::get_format_string_for_compu();
        let desc = if method.description.is_empty() {
            method.summary()
        } else {
            method.description.clone()
        };

        match method.conversion_type {
            CompuMethodType::LINEAR => {
                format!(
                    "    /begin COMPU_METHOD\n      {} \"{}\"\n      LINEAR \"{}\" \"{}\" \"{}\"\n      COEFFS {} {} 0.0 0.0 0.0 0.0\n    /end COMPU_METHOD\n\n",
                    method.name, desc, format_str, display_unit, display_unit, method.f, method.offset
                )
            }
            CompuMethodType::IDENTICAL => {
                format!(
                    "    /begin COMPU_METHOD\n      {} \"{}\"\n      IDENTICAL \"\" \"{}\" \"{}\"\n    /end COMPU_METHOD\n\n",
                    method.name, desc, display_unit, display_unit
                )
            }
            CompuMethodType::TAB_VERB => {
                let mut vtab_line = String::new();
                for pair in &method.verb_pairs {
                    let val = if pair.in_val == pair.in_val.trunc() {
                        pair.in_val as i64
                    } else {
                        pair.in_val as f64 as i64
                    };
                    vtab_line.push_str(&format!(" {} \"{}\"", val, pair.verbal));
                }
                let default_line = if method.default_value.is_empty() {
                    String::new()
                } else {
                    format!("\n      DEFAULT_VALUE \"{}\"", method.default_value)
                };
                format!(
                    "    /begin COMPU_METHOD\n      {} \"{}\"\n      TAB_VERB \"\" \"{}\" \"{}\"{}\n      COMPU_VTAB{}\n    /end COMPU_METHOD\n\n",
                    method.name, desc, display_unit, display_unit, default_line, vtab_line
                )
            }
            CompuMethodType::TAB_INTP => {
                let count = method.intp_pairs.len();
                let mut tab_lines = String::new();
                for pair in &method.intp_pairs {
                    tab_lines.push_str(&format!("\n      {} {}", pair.in_val, pair.out_val));
                }
                format!(
                    "    /begin COMPU_METHOD\n      {} \"{}\"\n      TAB_INTP \"{}\" \"{}\" \"{}\"\n      COMPU_TAB {} 2{}\n    /end COMPU_METHOD\n\n",
                    method.name, desc, format_str, display_unit, display_unit, count, tab_lines
                )
            }
        }
    }

    /// 保存一条 COMPU_METHOD：
    /// - 已存在的线性规则：只原地替换 F / OFFSET / 单位，其余写法原样保留
    /// - 已存在的其他受支持规则：类型不变时整块重新生成，类型变了则拒绝
    /// - 不存在：插到最后一个规则块之后
    pub fn save_compu_method(content: &str, method: &CompuMethod) -> Result<String> {
        let Some((start, end)) = Self::find_compu_method_block(content, &method.name) else {
            return Self::insert_compu_method_block(content, method);
        };

        let existing = &content[start..end];
        let block_lines: Vec<&str> = existing.lines().collect();
        let existing_type = Self::compu_method_type_keyword(&block_lines);

        if existing_type == "LINEAR" && method.conversion_type == CompuMethodType::LINEAR {
            let patched = Self::patch_linear_compu_method(existing, method)?;
            let mut result = String::with_capacity(content.len() + 16);
            result.push_str(&content[..start]);
            result.push_str(&patched);
            result.push_str(&content[end..]);
            return Ok(result);
        }
        if existing_type != method.conversion_type.to_string() {
            let shown = if existing_type.is_empty() {
                "未知"
            } else {
                existing_type.as_str()
            };
            return Err(anyhow::anyhow!(
                "规则 {} 已存在，类型是 {}，不能改成 {}；请换一个名字新建",
                method.name,
                shown,
                method.conversion_type
            ));
        }

        let block = Self::generate_compu_method_block_generic(method);
        let mut result = String::with_capacity(content.len() + block.len());
        result.push_str(&content[..start]);
        result.push_str(&block);
        result.push_str(&content[end..]);
        Ok(result)
    }

    /// 指定名字的规则块在全文中的范围（/begin 行行首到 /end 行行尾，含换行）；找不到为 None
    fn find_compu_method_block(content: &str, name: &str) -> Option<(usize, usize)> {
        let begin_marker = "/begin COMPU_METHOD";
        let end_marker = "/end COMPU_METHOD";

        let mut search_start = 0;
        loop {
            let begin_pos = search_start + content[search_start..].find(begin_marker)?;
            let end_pos = begin_pos + content[begin_pos..].find(end_marker)? + end_marker.len();
            let tokens: Vec<&str> = content[begin_pos..end_pos].split_whitespace().collect();
            if tokens.len() >= 3 && tokens[2] == name {
                let line_start = content[..begin_pos].rfind('\n').map(|p| p + 1).unwrap_or(0);
                let line_end = content[end_pos..]
                    .find('\n')
                    .map(|p| end_pos + p + 1)
                    .unwrap_or(content.len());
                return Some((line_start, line_end));
            }
            search_start = end_pos;
        }
    }

    /// 把新规则插到最后一个 /end COMPU_METHOD 行之后；不能落在该行行首，否则会拼进上一个块内部
    fn insert_compu_method_block(content: &str, method: &CompuMethod) -> Result<String> {
        let block = Self::generate_compu_method_block_generic(method);

        let (actual_insert_pos, leading) = match content.rfind("/end COMPU_METHOD") {
            Some(pos) => {
                let line_end = A2lGenerator::line_end_after_pos(content, pos);
                // /end 后面没有换行（文件到此为止）时补一个，避免新块拼在同一行
                let needs_newline = line_end == content.len() && !content.ends_with('\n');
                (line_end, if needs_newline { "\n" } else { "" })
            }
            None => {
                // 文件里还没有任何规则块：退回到首个变量块所在的整行之前
                let insert_pos = content
                    .find("/begin MEASUREMENT")
                    .or_else(|| content.find("/begin CHARACTERISTIC"))
                    .or_else(|| content.rfind("/end MODULE"))
                    .unwrap_or(content.len());
                let before = &content[..insert_pos];
                match before.rfind('\n') {
                    Some(last_newline) => {
                        let line_start = last_newline + 1;
                        if content[line_start..insert_pos].chars().all(|c| c.is_whitespace()) {
                            (line_start, "")
                        } else {
                            (insert_pos, "")
                        }
                    }
                    None => (0, ""),
                }
            }
        };

        let mut result = String::with_capacity(content.len() + block.len() + 1);
        result.push_str(&content[..actual_insert_pos]);
        result.push_str(leading);
        result.push_str(&block);
        result.push_str(&content[actual_insert_pos..]);
        Ok(result)
    }

    /// 原地修改线性规则的 F / OFFSET / 单位：只动这三处，格式串、排版都不变。
    /// 说明文字如果是自动生成的公式（y = f * x + o），跟着更新
    fn patch_linear_compu_method(existing: &str, method: &CompuMethod) -> Result<String> {
        let block_lines: Vec<&str> = existing.lines().collect();
        let old = Self::parse_compu_method_block(&block_lines)
            .context("修改线性规则失败：原规则块解析不了")?;
        let old_formula = format!("y = {} * x + {}", old.f, old.offset);
        let eol = if existing.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        // 名字所在的行：/begin 行上带名字，或名字另起一行（本工具生成的写法）
        let name_line = block_lines
            .iter()
            .position(|l| Self::split_tokens(l).contains(&method.name))
            .context("修改线性规则失败：规则块里找不到名字")?;

        let mut out = String::with_capacity(existing.len() + 16);
        for (idx, line) in block_lines.iter().enumerate() {
            let trimmed = line.trim_start();
            let indent = &line[..line.len() - trimmed.len()];
            let mut patched = line.to_string();

            if idx == name_line {
                // 名字行：说明文字是自动生成的公式时跟着更新
                if let Some(start) = line.find('"') {
                    if let Some(len) = line[start + 1..].find('"') {
                        if &line[start + 1..start + 1 + len] == old_formula {
                            patched = format!(
                                "{}\"y = {} * x + {}\"",
                                &line[..start],
                                method.f,
                                method.offset
                            );
                        }
                    }
                }
            } else if trimmed.starts_with("COEFFS") {
                // COEFFS a b ... / COEFFS_LINEAR a b：只换前两个数
                let mut tokens: Vec<String> =
                    trimmed.split_whitespace().map(|t| t.to_string()).collect();
                if tokens.len() >= 3 {
                    tokens[1] = method.f.to_string();
                    tokens[2] = method.offset.to_string();
                    patched = format!("{}{}", indent, tokens.join(" "));
                }
            } else if trimmed.starts_with("LINEAR") {
                // 类型行：LINEAR "格式" "单位" ["说明"]。只换单位；
                // 说明位如果原来重复的是单位（本工具的写法），一并跟着换
                let unit = format!("\"{}\"", method.unit);
                let mut tokens = Self::split_tokens(trimmed);
                if tokens.len() < 2 {
                    tokens.push("\"\"".to_string());
                }
                if tokens.len() < 3 {
                    tokens.push(unit);
                } else {
                    let duplicated = tokens
                        .get(3)
                        .map(|t| *t == format!("\"{}\"", old.unit))
                        .unwrap_or(false);
                    if duplicated {
                        tokens[3] = unit.clone();
                    }
                    tokens[2] = unit;
                }
                patched = format!("{}{}", indent, tokens.join(" "));
            }

            out.push_str(&patched);
            if idx + 1 < block_lines.len() || existing.ends_with('\n') {
                out.push_str(eol);
            }
        }
        Ok(out)
    }
    pub fn delete_compu_method(content: &str, name: &str) -> Result<String> {
        let begin_marker = "/begin COMPU_METHOD";
        let end_marker = "/end COMPU_METHOD";

        let mut find_result: Option<(usize, usize)> = None;
        let mut search_start = 0;
        loop {
            if let Some(begin_pos) = content[search_start..].find(begin_marker) {
                let abs_begin = search_start + begin_pos;
                if let Some(rel_end) = content[abs_begin..].find(end_marker) {
                    let abs_end = abs_begin + rel_end + end_marker.len();
                    let block_text = &content[abs_begin..abs_end];
                    let tokens: Vec<&str> = block_text.split_whitespace().collect();
                    if tokens.len() >= 3 && tokens[2] == name {
                        let line_start = content[..abs_begin].rfind('\n').map(|p| p + 1).unwrap_or(0);
                        let line_end = content[abs_end..].find('\n').map(|p| abs_end + p + 1).unwrap_or(content.len());
                        find_result = Some((line_start, line_end));
                        break;
                    }
                    search_start = abs_end;
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        if let Some((start, end)) = find_result {
            let mut result = String::new();
            result.push_str(&content[..start]);
            result.push_str(&content[end..]);
            Ok(result)
        } else {
            Ok(content.to_string())
        }
    }

    pub fn count_compu_method_refs(content: &str, name: &str) -> usize {
        let variables = A2lParser::parse_all_variables(content);
        variables.iter().filter(|v| v.compu_method.as_deref() == Some(name)).count()
    }

    pub fn preview_compu_method(method: &CompuMethod, raw_values: &[f64]) -> Vec<PreviewResult> {
        raw_values
            .iter()
            .map(|&raw| {
                match method.conversion_type {
                    CompuMethodType::LINEAR => PreviewResult {
                        raw,
                        physical: Some(method.f * raw + method.offset),
                        verbal: None,
                    },
                    CompuMethodType::IDENTICAL => PreviewResult {
                        raw,
                        physical: Some(raw),
                        verbal: None,
                    },
                    CompuMethodType::TAB_VERB => {
                        let verbal = method
                            .verb_pairs
                            .iter()
                            .find(|p| (p.in_val - raw).abs() < f64::EPSILON)
                            .map(|p| p.verbal.clone())
                            .unwrap_or_else(|| {
                                if method.default_value.is_empty() {
                                    "N/A".to_string()
                                } else {
                                    method.default_value.clone()
                                }
                            });
                        PreviewResult {
                            raw,
                            physical: None,
                            verbal: Some(verbal),
                        }
                    }
                    CompuMethodType::TAB_INTP => {
                        let physical = if method.intp_pairs.is_empty() {
                            raw
                        } else if method.intp_pairs.len() == 1 {
                            method.intp_pairs[0].out_val
                        } else {
                            let first = method.intp_pairs.first().unwrap();
                            let last = method.intp_pairs.last().unwrap();
                            if raw <= first.in_val {
                                first.out_val
                            } else if raw >= last.in_val {
                                last.out_val
                            } else {
                                let mut result = last.out_val;
                                for window in method.intp_pairs.windows(2) {
                                    let (p0, p1) = (window[0].clone(), window[1].clone());
                                    if raw >= p0.in_val && raw <= p1.in_val {
                                        let denom = p1.in_val - p0.in_val;
                                        if denom.abs() < f64::EPSILON {
                                            result = p0.out_val;
                                        } else {
                                            let t = (raw - p0.in_val) / denom;
                                            result = p0.out_val + t * (p1.out_val - p0.out_val);
                                        }
                                        break;
                                    }
                                }
                                result
                            }
                        };
                        PreviewResult {
                            raw,
                            physical: Some(physical),
                            verbal: None,
                        }
                    }
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewResult {
    pub raw: f64,
    pub physical: Option<f64>,
    pub verbal: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_symbol_link_from_a2l_variable() {
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MEASUREMENT DisplayName ""
      UWORD NO_COMPU_METHOD 0 0 0 65535
      ECU_ADDRESS 0x00000000
      SYMBOL_LINK "RealSymbol" 0
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let variables = A2lParser::parse_all_variables(content);

        assert_eq!(variables.len(), 1);
        assert_eq!(variables[0].name, "DisplayName");
        assert_eq!(variables[0].symbol_link.as_deref(), Some("RealSymbol"));
    }

    #[test]
    fn updates_characteristic_value_and_link_map_addresses() {
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin CHARACTERISTIC CalValue ""
      VALUE 0x00000000 UWord 0 NO_COMPU_METHOD 0 65535
      /begin IF_DATA CANAPE_EXT
        100
        LINK_MAP "CalValue" 0x00000000 0 0 0 1 0x8F 0
      /end IF_DATA
    /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#;
        let edits = vec![VariableEdit {
            action: "modify".to_string(),
            original_name: "CalValue".to_string(),
            changes: Some(VariableChanges {
                name: None,
                address: Some("0x20000026".to_string()),
                data_type: None,
                var_type: None,
                bit_mask: None,
                byte_order: None,
                compu_method: None,
                f: None,
                offset: None,
                unit: None,
                symbol_link: None,
            }),
            entry: None,
            export_mode: None,
        }];

        let (updated, result) =
            A2lGenerator::apply_changes(content, &edits, Endianness::Little).unwrap();

        assert_eq!(result.modified, 1);
        assert!(updated.contains("VALUE 0x20000026 UWord 0 NO_COMPU_METHOD 0 65535"));
        assert!(updated.contains("LINK_MAP \"CalValue\" 0x20000026 0 0 0 1 0x8F 0"));
    }

    #[test]
    fn characteristic_limits_use_type_range() {
        let entry = A2lEntry::new(
            "AccY_can".to_string(),
            0x70027538,
            4,
            "FLOAT32_IEEE".to_string(),
            "float".to_string(),
        );
        let block = A2lGenerator::generate_characteristic_block_with_record_layout(
            &entry,
            None,
            Endianness::Little,
            "ValFloat32IEEE",
        );

        // MaxDiff 保持字面量 0，下限取类型最小值而非写死 0
        assert!(block
            .contains("VALUE 0x70027538 ValFloat32IEEE 0 NO_COMPU_METHOD -3.4E38 3.4E38"));
        assert!(block.contains("EXTENDED_LIMITS -3.4E38 3.4E38"));
    }

    #[test]
    fn parses_compu_method_from_characteristic_value_line() {
        // 同时覆盖规范布局（含 MaxDiff）与省略 MaxDiff 的布局
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin CHARACTERISTIC CalValue ""
      VALUE 0x20000026 ValUByte 0 CM_CalValue 0 255
      EXTENDED_LIMITS 0 255
      SYMBOL_LINK "CalValue" 0
    /end CHARACTERISTIC
    /begin CHARACTERISTIC LegacyValue ""
      VALUE 0x20000030 ValUByte CM_Legacy 0 255
    /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#;

        let variables = A2lParser::parse_all_variables(content);

        assert_eq!(variables.len(), 2);
        assert_eq!(variables[0].name, "CalValue");
        assert_eq!(variables[0].address.as_deref(), Some("0x20000026"));
        assert_eq!(variables[0].compu_method.as_deref(), Some("CM_CalValue"));
        assert_eq!(variables[1].name, "LegacyValue");
        assert_eq!(variables[1].compu_method.as_deref(), Some("CM_Legacy"));
    }

    fn linear_edit(name: &str, f: f64, offset: f64, unit: Option<&str>) -> VariableEdit {
        VariableEdit {
            action: "modify".to_string(),
            original_name: name.to_string(),
            changes: Some(VariableChanges {
                name: None,
                address: None,
                data_type: None,
                var_type: None,
                bit_mask: None,
                byte_order: None,
                compu_method: None,
                f: Some(f),
                offset: Some(offset),
                unit: unit.map(|s| s.to_string()),
                symbol_link: None,
            }),
            entry: None,
            export_mode: None,
        }
    }

    #[test]
    fn apply_linear_conversion_resolves_and_roundtrips() {
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MEASUREMENT Speed ""
      UWORD NO_COMPU_METHOD 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let (updated, _) = A2lGenerator::apply_changes(
            content,
            &[linear_edit("Speed", 0.1, 0.0, Some("km/h"))],
            Endianness::Little,
        )
        .unwrap();

        // CM 名称编入单位，变量引用它
        assert!(updated.contains("CM_F0_1_O0_km_h"));
        assert!(updated.contains("UWORD CM_F0_1_O0_km_h 0 65535"));
        assert!(updated.contains("COEFFS 0.1 0 0.0 0.0 0.0 0.0"));

        // 回显：从真实 CM 块解析出类型、系数、单位
        let variables = A2lParser::parse_all_variables(&updated);
        assert_eq!(variables[0].compu_type.as_deref(), Some("LINEAR"));
        assert_eq!(variables[0].f, Some(0.1));
        assert_eq!(variables[0].offset, Some(0.0));
        assert_eq!(variables[0].unit.as_deref(), Some("km/h"));
    }

    #[test]
    fn same_coeffs_with_different_unit_do_not_share_compu_method() {
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin COMPU_METHOD
      CM_F0_1_O0_V "y = 0.1 * x + 0"
      LINEAR "%10.4" "V" "V"
      COEFFS 0.1 0 0.0 0.0 0.0 0.0
    /end COMPU_METHOD
    /begin MEASUREMENT VoltA ""
      UWORD CM_F0_1_O0_V 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
    /begin MEASUREMENT CurrB ""
      UWORD NO_COMPU_METHOD 0 65535
      ECU_ADDRESS 0x00000004
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let (updated, _) = A2lGenerator::apply_changes(
            content,
            &[linear_edit("CurrB", 0.1, 0.0, Some("A"))],
            Endianness::Little,
        )
        .unwrap();

        // 同系数不同单位：不复用 V 的 CM，新建带 A 后缀的
        assert!(updated.contains("UWORD CM_F0_1_O0_A 0 65535"));
        assert!(!updated.contains("UWORD CM_F0_1_O0_V 0 65535\n      ECU_ADDRESS 0x00000004"));

        // 无单位的同系数请求也不复用带单位的 CM
        let (updated2, _) = A2lGenerator::apply_changes(
            content,
            &[linear_edit("CurrB", 0.1, 0.0, None)],
            Endianness::Little,
        )
        .unwrap();
        assert!(updated2.contains("UWORD CM_F0_1_O0 0 65535"));
    }

    #[test]
    fn linear_conversion_never_matches_tab_verb_method() {
        // 文字表 COEFFS 缺省时解析为 f=1/offset=0，但类型不是 LINEAR，去重必须跳过
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin COMPU_METHOD
      CM_STATES "状态表"
      TAB_VERB "%3.0" "" ""
      COMPU_VTAB 0 "OFF" 1 "ON"
    /end COMPU_METHOD
    /begin MEASUREMENT StateA ""
      UWORD CM_STATES 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
    /begin MEASUREMENT RawB ""
      UWORD NO_COMPU_METHOD 0 65535
      ECU_ADDRESS 0x00000004
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let (updated, _) = A2lGenerator::apply_changes(
            content,
            &[linear_edit("RawB", 1.0, 0.0, None)],
            Endianness::Little,
        )
        .unwrap();

        assert!(updated.contains("UWORD CM_F1_O0 0 65535"));
        assert!(!updated.contains("UWORD CM_STATES 0 65535\n      ECU_ADDRESS 0x00000004"));

        // 文字表变量的类型与项数回显
        let variables = A2lParser::parse_all_variables(&updated);
        let state_a = variables.iter().find(|v| v.name == "StateA").unwrap();
        assert_eq!(state_a.compu_type.as_deref(), Some("TAB_VERB"));
        assert_eq!(state_a.compu_pair_count, Some(2));
    }

    #[test]
    fn saving_new_compu_method_inserts_after_last_block() {
        // 新规则必须插在最后一个 /end COMPU_METHOD 之后；落在该行行首会拼进上一条规则的内部，
        // 导致上一条规则（这里是文字表）读不出来
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin COMPU_METHOD CM_SCALE ""
      LINEAR "%3.1" ""
      COEFFS_LINEAR 0.5 0
    /end COMPU_METHOD

    /begin COMPU_METHOD CM_STATES "状态表"
      TAB_VERB "%3.0" "" ""
      COMPU_VTAB 0 "OFF" 1 "ON"
    /end COMPU_METHOD

    /begin MEASUREMENT StateA ""
      UWORD CM_STATES 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let saved = A2lParser::save_compu_method(
            content,
            &CompuMethod::linear("CM_TEMP", 0.1, -40.0, "degC"),
        )
        .unwrap();

        // 原有两条规则都还能读出来，文字表的项数没丢
        let methods = A2lParser::parse_compu_methods(&saved);
        let names: Vec<&str> = methods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["CM_SCALE", "CM_STATES", "CM_TEMP"]);
        let states = methods.iter().find(|m| m.name == "CM_STATES").unwrap();
        assert_eq!(states.verb_pairs.len(), 2);

        // 文字表变量照旧识别为 TAB_VERB
        let variables = A2lParser::parse_all_variables(&saved);
        let state_a = variables.iter().find(|v| v.name == "StateA").unwrap();
        assert_eq!(state_a.compu_type.as_deref(), Some("TAB_VERB"));
    }

    #[test]
    fn clearing_conversion_writes_no_compu_method() {
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MEASUREMENT Speed ""
      UWORD CM_F0_1_O0 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let edits = vec![VariableEdit {
            action: "modify".to_string(),
            original_name: "Speed".to_string(),
            changes: Some(VariableChanges {
                name: None,
                address: None,
                data_type: None,
                var_type: None,
                bit_mask: None,
                byte_order: None,
                compu_method: Some("NO_COMPU_METHOD".to_string()),
                f: None,
                offset: None,
                unit: None,
                symbol_link: None,
            }),
            entry: None,
            export_mode: None,
        }];

        let (updated, _) = A2lGenerator::apply_changes(content, &edits, Endianness::Little).unwrap();

        assert!(updated.contains("UWORD NO_COMPU_METHOD 0 65535"));
        assert!(!updated.contains("UWORD CM_F0_1_O0"));
    }

    #[test]
    fn unsupported_compu_type_is_not_treated_as_linear() {
        // 公式类规则不能当成 F=1 的线性规则：不进规则列表，引用它的变量带上类型关键字供前端保护
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin COMPU_METHOD NewFormula ""
      FORM "%6.3" ""
      /begin FORMULA
        ""
      /end FORMULA
    /end COMPU_METHOD
    /begin MEASUREMENT Calc ""
      UWORD NewFormula 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let parsed = A2lParser::parse_a2l(content);
        assert!(parsed.compu_methods.is_empty());

        let calc = parsed.variables.iter().find(|v| v.name == "Calc").unwrap();
        assert_eq!(calc.compu_type.as_deref(), Some("FORM"));
        assert_eq!((calc.f, calc.offset), (None, None));
    }

    #[test]
    fn linear_unit_is_read_from_unit_position() {
        // 类型行是：LINEAR "格式" "单位"；只带格式和单位两个参数的写法也要读出单位
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin COMPU_METHOD Rpm ""
      LINEAR "%3.1" "rpm"
      COEFFS_LINEAR 0.25 0
    /end COMPU_METHOD
    /begin MEASUREMENT DemoSpeed ""
      UWORD Rpm 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let rpm = A2lParser::parse_compu_methods(content).remove(0);
        assert_eq!((rpm.unit.as_str(), rpm.f, rpm.offset), ("rpm", 0.25, 0.0));
        let speed = A2lParser::parse_all_variables(content).remove(0);
        assert_eq!(speed.unit.as_deref(), Some("rpm"));
    }

    #[test]
    fn referenced_text_table_reports_real_pair_count() {
        // 文字表写在别处的表块里（COMPU_TAB_REF），项数要到表块里数
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin COMPU_METHOD State.Table ""
      TAB_VERB "%6.3" ""
      COMPU_TAB_REF State.TABLE
    /end COMPU_METHOD
    /begin COMPU_VTAB State.TABLE "" TAB_VERB 2
      0 "Off"
      1 "On"
      DEFAULT_VALUE ""
    /end COMPU_VTAB
    /begin MEASUREMENT StateA ""
      UBYTE State.Table 0 2
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let parsed = A2lParser::parse_a2l(content);
        // 表项不在规则块里：规则自己数出来是 0，解析结果里带着表块的真实项数
        assert_eq!(parsed.compu_methods[0].verb_pairs.len(), 0);
        assert_eq!(parsed.tab_ref_pairs.get("State.Table"), Some(&2));

        let state_a = parsed.variables.iter().find(|v| v.name == "StateA").unwrap();
        assert_eq!(state_a.compu_type.as_deref(), Some("TAB_VERB"));
        assert_eq!(state_a.compu_pair_count, Some(2));
    }

    #[test]
    fn editing_linear_rule_only_touches_coeffs_and_unit() {
        // 改线性规则只换 F / OFFSET / 单位：原有写法（单行 COEFFS_LINEAR、格式串、空说明）保持不变
        let content = r#"
/begin MODULE M ""
    /begin COMPU_METHOD Acc ""
      LINEAR "%3.1" ""
      COEFFS_LINEAR 0.0625 0
    /end COMPU_METHOD

    /begin MEASUREMENT AccX ""
      SWORD Acc 0 32767
    /end MEASUREMENT
/end MODULE
"#;

        let saved = A2lParser::save_compu_method(
            content,
            &CompuMethod::linear("Acc", 0.5, 40.0, "kPa"),
        )
        .unwrap();

        let expected = r#"
/begin MODULE M ""
    /begin COMPU_METHOD Acc ""
      LINEAR "%3.1" "kPa"
      COEFFS_LINEAR 0.5 40
    /end COMPU_METHOD

    /begin MEASUREMENT AccX ""
      SWORD Acc 0 32767
    /end MEASUREMENT
/end MODULE
"#;
        assert_eq!(saved, expected);
    }

    #[test]
    fn editing_tool_made_rule_updates_its_formula_description() {
        // 本工具生成的规则：说明是自动公式，单位在说明位重复了一次，改系数时两处都要跟着变
        let content = r#"
/begin MODULE M ""
    /begin COMPU_METHOD
      Temp_C "y = 0.1 * x + -40"
      LINEAR "%10.4" "degC" "degC"
      COEFFS 0.1 -40 0.0 0.0 0.0 0.0
    /end COMPU_METHOD
/end MODULE
"#;

        let saved = A2lParser::save_compu_method(
            content,
            &CompuMethod::linear("Temp_C", 0.2, -50.0, "K"),
        )
        .unwrap();

        assert!(saved.contains("Temp_C \"y = 0.2 * x + -50\""));
        assert!(saved.contains("LINEAR \"%10.4\" \"K\" \"K\""));
        assert!(saved.contains("COEFFS 0.2 -50 0.0 0.0 0.0 0.0"));
    }

    #[test]
    fn saving_rule_over_different_type_is_rejected() {
        // 已有同名规则但类型不同：不许覆盖，否则会把原来的规则改坏
        let content = r#"
/begin MODULE M ""
    /begin COMPU_METHOD CM_STATES ""
      TAB_VERB "%3.0" "" ""
      COMPU_VTAB 0 "OFF" 1 "ON"
    /end COMPU_METHOD
    /begin COMPU_METHOD Formula ""
      FORM "%6.3" ""
    /end COMPU_METHOD
/end MODULE
"#;

        let error = A2lParser::save_compu_method(
            content,
            &CompuMethod::linear("CM_STATES", 0.1, 0.0, ""),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("不能改成 LINEAR"), "{error}");

        let error = A2lParser::save_compu_method(
            content,
            &CompuMethod::linear("Formula", 0.1, 0.0, ""),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("类型是 FORM"), "{error}");
    }

    #[test]
    fn batch_modify_updates_every_variable_in_one_pass() {
        // 一批变量同一次保存：全部改到，没选中的原样保留
        let content = r#"
/begin PROJECT P ""
  /begin MODULE M ""
    /begin MEASUREMENT A ""
      UWORD NO_COMPU_METHOD 0 65535
      ECU_ADDRESS 0x00000000
    /end MEASUREMENT
    /begin MEASUREMENT B ""
      UWORD NO_COMPU_METHOD 0 65535
      ECU_ADDRESS 0x00000002
    /end MEASUREMENT
    /begin MEASUREMENT C ""
      UWORD NO_COMPU_METHOD 0 65535
      ECU_ADDRESS 0x00000004
    /end MEASUREMENT
    /begin MEASUREMENT Keep ""
      UWORD NO_COMPU_METHOD 0 65535
      ECU_ADDRESS 0x00000006
    /end MEASUREMENT
  /end MODULE
/end PROJECT
"#;

        let edits = vec![
            linear_edit("A", 0.1, -40.0, Some("degC")),
            linear_edit("B", 0.1, -40.0, Some("degC")),
            linear_edit("C", 0.1, -40.0, Some("degC")),
        ];
        let (updated, result) =
            A2lGenerator::apply_changes(content, &edits, Endianness::Little).unwrap();

        assert_eq!(result.modified, 3);
        assert_eq!(
            updated
                .matches("UWORD CM_F0_1_N40_degC 0 65535")
                .count(),
            3
        );
        assert!(updated.contains("UWORD NO_COMPU_METHOD 0 65535\n      ECU_ADDRESS 0x00000006"));
        assert!(updated.contains("ECU_ADDRESS 0x00000004"));
    }

    /// 只改字节序的修改：别的字段都不动
    fn byte_order_edit(name: &str, endianness: Endianness) -> VariableEdit {
        VariableEdit {
            action: "modify".to_string(),
            original_name: name.to_string(),
            changes: Some(VariableChanges {
                name: None,
                address: None,
                data_type: None,
                var_type: None,
                bit_mask: None,
                byte_order: Some(endianness),
                compu_method: None,
                f: None,
                offset: None,
                unit: None,
                symbol_link: None,
            }),
            entry: None,
            export_mode: None,
        }
    }

    #[test]
    fn parses_byte_order_per_variable_and_module_default() {
        // 变量块里的 BYTE_ORDER 新旧拼写都认；没写的为 None，生效值看 MOD_COMMON 的默认
        let content = r#"
/begin MODULE M ""
  /begin MOD_COMMON
    DEPOSIT ABSOLUTE
    BYTE_ORDER MSB_LAST
  /end MOD_COMMON
  /begin MEASUREMENT BigWord ""
    UWORD NO_COMPU_METHOD 0 0 0 65535
    BYTE_ORDER MSB_FIRST
    ECU_ADDRESS 0x00000000
  /end MEASUREMENT
  /begin MEASUREMENT NewSpelling ""
    UWORD NO_COMPU_METHOD 0 0 0 65535
    BYTE_ORDER BIG_ENDIAN
    ECU_ADDRESS 0x00000002
  /end MEASUREMENT
  /begin CHARACTERISTIC Inherits ""
    VALUE 0x00000004 UWord 0 NO_COMPU_METHOD 0 255
  /end CHARACTERISTIC
/end MODULE
"#;

        let parsed = A2lParser::parse_a2l(content);

        assert_eq!(parsed.byte_order_default, Some(Endianness::Little));
        let order = |name: &str| {
            parsed
                .variables
                .iter()
                .find(|v| v.name == name)
                .unwrap()
                .byte_order
        };
        assert_eq!(order("BigWord"), Some(Endianness::Big));
        assert_eq!(order("NewSpelling"), Some(Endianness::Big));
        assert_eq!(order("Inherits"), None);
    }

    #[test]
    fn byte_order_default_needs_mod_common_declaration() {
        // 文件没声明默认字节序时为 None；变量块里的 BYTE_ORDER 不是模块级默认
        assert_eq!(
            A2lParser::parse_a2l("/begin MODULE M \"\"\n/end MODULE").byte_order_default,
            None
        );

        let undeclared = r#"
/begin MOD_COMMON
  DEPOSIT ABSOLUTE
/end MOD_COMMON
"#;
        assert_eq!(A2lParser::parse_a2l(undeclared).byte_order_default, None);

        let only_variable = r#"
/begin MEASUREMENT BigWord ""
  UWORD NO_COMPU_METHOD 0 0 0 65535
  BYTE_ORDER MSB_FIRST
/end MEASUREMENT
"#;
        assert_eq!(A2lParser::parse_a2l(only_variable).byte_order_default, None);
    }

    #[test]
    fn setting_byte_order_only_adds_that_line() {
        let content = r#"
/begin MEASUREMENT Speed ""
  UWORD NO_COMPU_METHOD 0 0 0 65535
  ECU_ADDRESS 0x00000000
  FORMAT "%5.0"
  SYMBOL_LINK "Speed" 0
/end MEASUREMENT
"#;
        let (updated, result) = A2lGenerator::apply_changes(
            content,
            &[byte_order_edit("Speed", Endianness::Big)],
            Endianness::Little,
        )
        .unwrap();

        // 只多出一行，位置在 FORMAT 之后，其余原样
        let expected = r#"
/begin MEASUREMENT Speed ""
  UWORD NO_COMPU_METHOD 0 0 0 65535
  ECU_ADDRESS 0x00000000
  FORMAT "%5.0"
  BYTE_ORDER MSB_FIRST
  SYMBOL_LINK "Speed" 0
/end MEASUREMENT
"#;
        assert_eq!(updated, expected);
        assert_eq!(result.modified, 1);
    }

    #[test]
    fn setting_byte_order_replaces_existing_value() {
        let content = r#"
/begin MEASUREMENT Speed ""
  UWORD NO_COMPU_METHOD 0 0 0 65535
  BYTE_ORDER MSB_LAST
  ECU_ADDRESS 0x00000000
/end MEASUREMENT
"#;

        let (updated, _) = A2lGenerator::apply_changes(
            content,
            &[byte_order_edit("Speed", Endianness::Big)],
            Endianness::Little,
        )
        .unwrap();

        assert_eq!(updated.matches("BYTE_ORDER").count(), 1);
        assert!(updated.contains("  BYTE_ORDER MSB_FIRST\n  ECU_ADDRESS 0x00000000"));
    }

    #[test]
    fn setting_byte_order_leaves_bit_mask_untouched() {
        // 手改字节序只动 BYTE_ORDER 这一行，位域掩码保持原样
        let content = r#"
/begin MEASUREMENT Flag ""
  ULONG NO_COMPU_METHOD 0 0 0 1
  BIT_MASK 0x800
  ECU_ADDRESS 0x00000000
  FORMAT "%10.0"
/end MEASUREMENT
"#;

        let (updated, _) = A2lGenerator::apply_changes(
            content,
            &[byte_order_edit("Flag", Endianness::Big)],
            Endianness::Little,
        )
        .unwrap();

        assert!(updated.contains(
            "  BIT_MASK 0x800\n  ECU_ADDRESS 0x00000000\n  FORMAT \"%10.0\"\n  BYTE_ORDER MSB_FIRST\n"
        ));
    }

    #[test]
    fn byte_order_line_follows_keyword_order() {
        // 没有 FORMAT：跟在 ECU_ADDRESS 之后；地址也没有：排在 SYMBOL_LINK 之前；空块：紧挨 /end 之前
        let content = r#"
/begin MEASUREMENT NoFormat ""
  UWORD NO_COMPU_METHOD 0 0 0 65535
  ECU_ADDRESS 0x00000000
/end MEASUREMENT
/begin CHARACTERISTIC Sparse ""
  ADDR_TYPE PADDR
  EXTENDED_LIMITS 0 255
  SYMBOL_LINK "Sparse" 0
/end CHARACTERISTIC
/begin MEASUREMENT Empty ""
  UBYTE NO_COMPU_METHOD 0 0 0 255
/end MEASUREMENT
"#;
        let edits = vec![
            byte_order_edit("NoFormat", Endianness::Big),
            byte_order_edit("Sparse", Endianness::Big),
            byte_order_edit("Empty", Endianness::Big),
        ];

        let (updated, result) =
            A2lGenerator::apply_changes(content, &edits, Endianness::Little).unwrap();

        assert_eq!(result.modified, 3);
        assert!(updated.contains(
            "  ECU_ADDRESS 0x00000000\n  BYTE_ORDER MSB_FIRST\n/end MEASUREMENT"
        ));
        assert!(updated.contains("  EXTENDED_LIMITS 0 255\n  BYTE_ORDER MSB_FIRST\n  SYMBOL_LINK"));
        assert!(updated.contains(
            "  UBYTE NO_COMPU_METHOD 0 0 0 255\n  BYTE_ORDER MSB_FIRST\n/end MEASUREMENT"
        ));
    }

    #[test]
    fn generated_blocks_write_explicit_byte_order() {
        let entry = A2lEntry::new(
            "Speed".to_string(),
            0x70000000,
            4,
            "ULONG".to_string(),
            "uint32_t".to_string(),
        );

        let measurement =
            A2lGenerator::generate_measurement_block_with_compu(&entry, None, Endianness::Big);
        assert!(measurement.contains("FORMAT \"%10.0\"\n      BYTE_ORDER MSB_FIRST\n"));

        let characteristic = A2lGenerator::generate_characteristic_block_with_record_layout(
            &entry,
            None,
            Endianness::Little,
            "__ULong_Value",
        );
        assert!(characteristic.contains("0 4294967295\n      BYTE_ORDER MSB_LAST\n"));
    }

    #[test]
    fn added_variable_carries_byte_order_and_reads_back() {
        let content = r#"
/begin MODULE M ""
/end MODULE
"#;
        let edits = vec![VariableEdit {
            action: "add".to_string(),
            original_name: String::new(),
            changes: None,
            entry: Some(A2lEntryInfo {
                full_name: "Speed".to_string(),
                address: 0x70000000,
                size: 4,
                a2l_type: "ULONG".to_string(),
                type_name: "uint32_t".to_string(),
                bit_offset: None,
                bit_size: None,
                symbol_link: None,
            }),
            export_mode: Some("measurement".to_string()),
        }];

        let (updated, result) =
            A2lGenerator::apply_changes(content, &edits, Endianness::Big).unwrap();

        assert_eq!(result.added, 1);
        assert_eq!(
            A2lParser::parse_all_variables(&updated)[0].byte_order,
            Some(Endianness::Big)
        );
    }

    /// 标定变量和观测变量混在一起的文件。标定变量的定义行覆盖带 MaxDiff、不带 MaxDiff、
    /// VAL_BLK、不规则空格四种写法
    fn mixed_a2l() -> &'static str {
        r#"
/begin MODULE M ""
    /begin COMPU_METHOD
      CM_Demo "y = 2 * x + 1"
      LINEAR "%10.4" "" ""
      COEFFS 2 1 0.0 0.0 0.0 0.0
    /end COMPU_METHOD
    /begin COMPU_METHOD
      CM_Old "y = x"
      LINEAR "%10.4" "" ""
      COEFFS 1 0 0.0 0.0 0.0 0.0
    /end COMPU_METHOD
    /begin CHARACTERISTIC CalWord ""
      VALUE 0x00001000 RowWord 0 NO_COMPU_METHOD 0 65535
      EXTENDED_LIMITS 0 65535
      FORMAT "%.15"
    /end CHARACTERISTIC
    /begin CHARACTERISTIC CalLegacy ""
      VALUE 0x00002000 RowWord CM_Old 0 65535
    /end CHARACTERISTIC
    /begin CHARACTERISTIC CalBlock ""
      VAL_BLK 0x00003000 ColByte 0 NO_COMPU_METHOD 0 255
      MATRIX_DIM 1
    /end CHARACTERISTIC
    /begin CHARACTERISTIC CalWide ""
      VALUE 0x0000A000   ColByte   0   NO_COMPU_METHOD   0   255
    /end CHARACTERISTIC
    /begin MEASUREMENT ObsA ""
      UWORD NO_COMPU_METHOD 0 0 0 65535
      ECU_ADDRESS 0x00004000
    /end MEASUREMENT
    /begin RECORD_LAYOUT RowWord
      FNC_VALUES 1 UWORD ROW_DIR DIRECT
    /end RECORD_LAYOUT
    /begin RECORD_LAYOUT ColByte
      FNC_VALUES 1 UBYTE COLUMN_DIR DIRECT
    /end RECORD_LAYOUT
/end MODULE
"#
    }

    /// 一条修改：只动传进来的闭包设到的属性
    fn change(f: impl FnOnce(&mut VariableChanges)) -> VariableChanges {
        let mut changes = VariableChanges {
            name: None,
            address: None,
            data_type: None,
            var_type: None,
            bit_mask: None,
            byte_order: None,
            compu_method: None,
            f: None,
            offset: None,
            unit: None,
            symbol_link: None,
        };
        f(&mut changes);
        changes
    }

    fn modify(name: &str, changes: VariableChanges) -> VariableEdit {
        VariableEdit {
            action: "modify".to_string(),
            original_name: name.to_string(),
            changes: Some(changes),
            entry: None,
            export_mode: None,
        }
    }

    fn delete(name: &str) -> VariableEdit {
        VariableEdit {
            action: "delete".to_string(),
            original_name: name.to_string(),
            changes: None,
            entry: None,
            export_mode: None,
        }
    }

    /// 给变量换一条转换规则的修改
    fn set_rule(name: &str, rule: &str) -> VariableEdit {
        modify(
            name,
            change(|c| c.compu_method = Some(rule.to_string())),
        )
    }

    /// 改变量数据类型的修改
    fn set_type(name: &str, data_type: &str) -> VariableEdit {
        modify(
            name,
            change(|c| c.data_type = Some(data_type.to_string())),
        )
    }

    /// apply_changes 的简写：小端，出错直接 panic
    fn apply(content: &str, edits: &[VariableEdit]) -> (String, SaveResult) {
        A2lGenerator::apply_changes(content, edits, Endianness::Little).unwrap()
    }

    /// 变量块的原文（/begin 行到 /end 行）
    fn block_text<'a>(content: &'a str, keyword: &str, name: &str) -> &'a str {
        let begin = format!("/begin {} {}", keyword, name);
        let end = format!("/end {}", keyword);
        let start = content.find(&begin).expect("找不到变量块");
        let end_at = start + content[start..].find(&end).expect("变量块没有结束") + end.len();
        &content[start..end_at]
    }

    fn variable(content: &str, name: &str) -> A2lVariable {
        A2lParser::parse_all_variables(content)
            .into_iter()
            .find(|v| v.name == name)
            .expect("解析不出这个变量")
    }

    #[test]
    fn sets_and_clears_compu_method_on_characteristic_definition_line() {
        // 标定变量的转换规则在定义行上（VALUE / VAL_BLK 开头），带不带 MaxDiff 都要认。
        // 只换规则那一个词，地址、布局、上下限、空格都不动
        let content = mixed_a2l();
        let (updated, result) = apply(
            content,
            &[
                set_rule("CalWord", "CM_Demo"),
                set_rule("CalLegacy", "CM_Demo"),
                set_rule("CalBlock", "CM_Demo"),
                set_rule("CalWide", "CM_Demo"),
            ],
        );

        assert_eq!((result.modified, result.skipped), (4, 0));
        assert!(updated.contains("VALUE 0x00001000 RowWord 0 CM_Demo 0 65535\n"));
        assert!(updated.contains("VALUE 0x00002000 RowWord CM_Demo 0 65535\n"));
        assert!(updated.contains("VAL_BLK 0x00003000 ColByte 0 CM_Demo 0 255\n"));
        assert!(updated.contains("VALUE 0x0000A000   ColByte   0   CM_Demo   0   255\n"));
        // 定义行以外的内容原样
        assert!(updated.contains("      EXTENDED_LIMITS 0 65535\n      FORMAT \"%.15\"\n"));
        assert_eq!(
            block_text(&updated, "MEASUREMENT", "ObsA"),
            block_text(content, "MEASUREMENT", "ObsA")
        );

        // 回读：四个标定变量都挂上了这条线性规则
        for name in ["CalWord", "CalLegacy", "CalBlock", "CalWide"] {
            let v = variable(&updated, name);
            assert_eq!(v.compu_method.as_deref(), Some("CM_Demo"), "{name}");
            assert_eq!(v.compu_type.as_deref(), Some("LINEAR"), "{name}");
            assert_eq!((v.f, v.offset), (Some(2.0), Some(1.0)), "{name}");
        }
        assert_eq!(A2lParser::count_compu_method_refs(&updated, "CM_Demo"), 4);
        assert_eq!(A2lParser::count_compu_method_refs(&updated, "CM_Old"), 0);

        // 关闭转换：规则换回 NO_COMPU_METHOD
        let (updated, result) = apply(
            &updated,
            &[
                set_rule("CalLegacy", "NO_COMPU_METHOD"),
                set_rule("CalBlock", "NO_COMPU_METHOD"),
            ],
        );

        assert_eq!((result.modified, result.skipped), (2, 0));
        assert!(updated.contains("VALUE 0x00002000 RowWord NO_COMPU_METHOD 0 65535\n"));
        assert!(updated.contains("VAL_BLK 0x00003000 ColByte 0 NO_COMPU_METHOD 0 255\n"));
        assert_eq!(variable(&updated, "CalLegacy").compu_type, None);
        assert_eq!(variable(&updated, "CalBlock").compu_type, None);
    }

    #[test]
    fn reads_characteristic_data_type_from_record_layout() {
        // 标定变量的数据类型不在定义行上：那里写的是 RECORD_LAYOUT 的名字，
        // 类型要到布局的 FNC_VALUES 上查。VAL_BLK 的地址和规则也读得出来
        let content = mixed_a2l();
        let word = variable(content, "CalWord");
        assert_eq!(word.data_type, "UWORD");
        assert_eq!(word.address.as_deref(), Some("0x00001000"));
        let block = variable(content, "CalBlock");
        assert_eq!(
            (
                block.data_type.as_str(),
                block.address.as_deref(),
                block.compu_method.as_deref()
            ),
            ("UBYTE", Some("0x00003000"), Some("NO_COMPU_METHOD"))
        );
        let legacy = variable(content, "CalLegacy");
        assert_eq!(legacy.compu_method.as_deref(), Some("CM_Old"));
        assert_eq!(legacy.compu_type.as_deref(), Some("LINEAR"));

        // 布局没定义、或 FNC_VALUES 不是认识的数据类型：data_type 留空
        let content = r#"/begin MODULE M ""
    /begin CHARACTERISTIC CalSparse ""
      VAL_BLK 0x0000B000 NoSuchLayout 0 CM_Demo 0 255
    /end CHARACTERISTIC
    /begin RECORD_LAYOUT OddType
      FNC_VALUES 1 NOT_A_TYPE ROW_DIR DIRECT
    /end RECORD_LAYOUT
    /begin RECORD_LAYOUT AxOnly
      AXIS_PTS_X 1 UBYTE INDEX_INCR DIRECT
    /end RECORD_LAYOUT
    /begin CHARACTERISTIC CalOdd ""
      VALUE 0x0000C000 OddType 0 NO_COMPU_METHOD 0 255
    /end CHARACTERISTIC
    /begin CHARACTERISTIC CalAxis ""
      VALUE 0x0000D000 AxOnly 0 NO_COMPU_METHOD 0 255
    /end CHARACTERISTIC
    /begin RECORD_LAYOUT RowWord
      FNC_VALUES 1 UWORD ROW_DIR DIRECT
    /end RECORD_LAYOUT
/end MODULE
"#;
        // 规则照样读得出来，只有类型是空的
        assert_eq!(variable(content, "CalSparse").data_type, "");
        assert_eq!(
            variable(content, "CalSparse").compu_method.as_deref(),
            Some("CM_Demo")
        );
        assert_eq!(variable(content, "CalOdd").data_type, "");
        assert_eq!(variable(content, "CalAxis").data_type, "");
        // 只收带 FNC_VALUES 的布局，按文件里的先后
        assert_eq!(
            A2lParser::parse_record_layout_types(content),
            vec![
                ("OddType".to_string(), "NOT_A_TYPE".to_string()),
                ("RowWord".to_string(), "UWORD".to_string()),
            ]
        );

        // CRLF、长得像的关键字、注释里的 FNC_VALUES、没有 /end 的块都认得对
        let content = "/begin MODULE M \"\"\r\n\
            /begin RECORD_LAYOUT_Step 0 RowWord\r\n\
              STEP 1\r\n\
            /end RECORD_LAYOUT_Step\r\n\
            /begin RECORD_LAYOUT RowWord \"desc\" /* FNC_VALUES 1 SBYTE */\r\n\
              /* FNC_VALUES 1 SBYTE */\r\n\
              ALIGNMENT_BYTE 1\r\n\
              FNC_VALUES 1 UWORD ROW_DIR DIRECT\r\n\
              AXIS_PTS_X 1 UBYTE INDEX_INCR DIRECT\r\n\
            /end RECORD_LAYOUT\r\n\
            /begin RECORD_LAYOUT RowWord\r\n\
              FNC_VALUES 1 SBYTE ROW_DIR DIRECT\r\n\
            /end RECORD_LAYOUT\r\n\
            /begin RECORD_LAYOUT AxOnly\r\n\
              AXIS_PTS_X 1 UBYTE INDEX_INCR DIRECT\r\n\
            /end RECORD_LAYOUT\r\n\
            /begin RECORD_LAYOUT NoEnd\r\n\
              FNC_VALUES 1 ULONG ROW_DIR DIRECT\r\n";
        assert_eq!(
            A2lParser::parse_record_layout_types(content),
            vec![
                ("RowWord".to_string(), "UWORD".to_string()),
                ("NoEnd".to_string(), "ULONG".to_string()),
            ]
        );
    }

    #[test]
    fn changes_characteristic_data_type_by_swapping_record_layout() {
        // 标定变量改数据类型 = 把定义行上的布局名换成文件里现成的、FNC_VALUES 是目标类型的布局。
        // 只换那一个词
        let content = mixed_a2l();

        // UWORD -> UBYTE：候选名（UByte、__UBYTE_Z …）一个都没有，按文件顺序取第一个 UBYTE 布局
        let (updated, result) = apply(content, &[set_type("CalWord", "UBYTE")]);
        assert_eq!((result.modified, result.skipped), (1, 0));
        assert_eq!(
            block_text(&updated, "CHARACTERISTIC", "CalWord"),
            block_text(content, "CHARACTERISTIC", "CalWord")
                .replace("VALUE 0x00001000 RowWord", "VALUE 0x00001000 ColByte")
        );
        assert_eq!(variable(&updated, "CalWord").data_type, "UBYTE");

        // 同一次修改里地址、规则、类型一起改：各换各的词
        let (updated, result) = apply(
            &updated,
            &[modify("CalWord", change(|c| {
                c.address = Some("0x00005000".to_string());
                c.compu_method = Some("CM_Demo".to_string());
                c.data_type = Some("UWORD".to_string());
            }))],
        );
        assert_eq!((result.modified, result.skipped), (1, 0));
        assert!(updated.contains("VALUE 0x00005000 RowWord 0 CM_Demo 0 65535\n"));
        let word = variable(&updated, "CalWord");
        assert_eq!(
            (
                word.data_type.as_str(),
                word.address.as_deref(),
                word.compu_method.as_deref()
            ),
            ("UWORD", Some("0x00005000"), Some("CM_Demo"))
        );

        // 类型本来就一样：布局名不动，仍算改到
        let (updated, result) = apply(content, &[set_type("CalBlock", "UBYTE")]);
        assert_eq!((result.modified, result.skipped), (1, 0));
        assert_eq!(
            block_text(&updated, "CHARACTERISTIC", "CalBlock"),
            block_text(content, "CHARACTERISTIC", "CalBlock")
        );

        // 当前布局在文件里没定义：照样能换成目标类型的现成布局
        let (updated, result) = apply(
            "/begin CHARACTERISTIC CalSparse \"\"\n\
             \x20 VAL_BLK 0x0000B000 NoSuchLayout 0 NO_COMPU_METHOD 0 255\n\
             /end CHARACTERISTIC\n\
             /begin RECORD_LAYOUT RowWord\n\
             \x20 FNC_VALUES 1 UWORD ROW_DIR DIRECT\n\
             /end RECORD_LAYOUT\n",
            &[set_type("CalSparse", "UWORD")],
        );
        assert_eq!((result.modified, result.skipped), (1, 0));
        assert!(updated.contains("VAL_BLK 0x0000B000 RowWord 0 NO_COMPU_METHOD 0 255"));
    }

    #[test]
    fn record_layout_for_new_data_type_prefers_candidate_names() {
        // 目标类型有好几个现成布局时，先用候选名（和新增标定变量同一套选法），哪怕它排在文件后面
        let content = "
/begin MODULE M \"\"
    /begin CHARACTERISTIC CalWord \"\"
      VALUE 0x00001000 RowWord 0 NO_COMPU_METHOD 0 65535
    /end CHARACTERISTIC
    /begin RECORD_LAYOUT ColByte
      FNC_VALUES 1 UBYTE COLUMN_DIR DIRECT
    /end RECORD_LAYOUT
    /begin RECORD_LAYOUT UByte
      FNC_VALUES 1 UBYTE ROW_DIR DIRECT
    /end RECORD_LAYOUT
    /begin RECORD_LAYOUT RowWord
      FNC_VALUES 1 UWORD ROW_DIR DIRECT
    /end RECORD_LAYOUT
/end MODULE
";
        let (updated, _) = apply(content, &[set_type("CalWord", "UBYTE")]);

        assert!(updated.contains("VALUE 0x00001000 UByte 0 NO_COMPU_METHOD 0 65535\n"));
        assert_eq!(variable(&updated, "CalWord").data_type, "UBYTE");
    }

    #[test]
    fn changing_characteristic_data_type_without_matching_record_layout_fails() {
        // 文件里没有目标类型的 RECORD_LAYOUT：整次修改报错，不写悬空的布局名
        let content = mixed_a2l();
        let edit = set_type("CalWord", "ULONG");
        let error = A2lGenerator::apply_changes(content, &[edit], Endianness::Little)
            .err()
            .expect("没有 ULONG 的布局，应当报错")
            .to_string();

        assert!(error.contains("CalWord"), "{error}");
        assert!(error.contains("ULONG"), "{error}");
        assert!(error.contains("RECORD_LAYOUT"), "{error}");
    }

    #[test]
    fn conversion_change_without_a_line_to_write_it_is_not_counted() {
        // 块里没有写转换规则 / 数据类型的那一行（这里的写法解析器不认）：这一条不算改到，
        // 不能报成功；名称等其他属性照常改
        let content = "
/begin MODULE M \"\"
    /begin CHARACTERISTIC CalNoHead \"\"
      ECU_ADDRESS 0x00006000
    /end CHARACTERISTIC
    /begin MEASUREMENT ObsNoType \"\"
      ECU_ADDRESS 0x00007000
    /end MEASUREMENT
    /begin COMPU_METHOD
      CM_Demo \"y = x\"
      LINEAR \"%10.4\" \"\" \"\"
      COEFFS 1 0 0.0 0.0 0.0 0.0
    /end COMPU_METHOD
/end MODULE
";
        let (updated, result) = apply(
            content,
            &[set_rule("CalNoHead", "CM_Demo"), set_rule("ObsNoType", "CM_Demo")],
        );
        assert_eq!((result.modified, result.skipped), (0, 2));
        assert_eq!(updated, content);
        assert_eq!(A2lParser::count_compu_method_refs(&updated, "CM_Demo"), 0);

        // 观测变量改类型同理
        let (_, result) = apply(content, &[set_type("ObsNoType", "UWORD")]);
        assert_eq!((result.modified, result.skipped), (0, 1));

        // 改名称不依赖那一行
        let edit = modify("CalNoHead", change(|c| c.name = Some("CalRenamed".to_string())));
        let (updated, result) = apply(content, &[edit]);
        assert_eq!((result.modified, result.skipped), (1, 0));
        assert!(updated.contains("/begin CHARACTERISTIC CalRenamed \"\"\n"));
    }

    #[test]
    fn modifying_or_deleting_unknown_variables_counts_as_skipped() {
        // 文件里没有的名字：什么都没改，不能算进 modified / deleted
        let content = mixed_a2l();
        let (updated, result) = apply(
            content,
            &[set_rule("NoSuchVar", "CM_Demo"), set_rule("CalWord", "CM_Demo")],
        );
        assert_eq!((result.modified, result.skipped), (1, 1));
        assert_eq!(
            block_text(&updated, "CHARACTERISTIC", "CalWord"),
            block_text(content, "CHARACTERISTIC", "CalWord")
                .replace("RowWord 0 NO_COMPU_METHOD", "RowWord 0 CM_Demo")
        );

        let (updated, result) = apply(content, &[delete("NoSuchVar"), delete("CalBlock")]);
        assert_eq!(
            (result.modified, result.deleted, result.skipped),
            (0, 1, 1)
        );
        assert!(updated.contains("/begin CHARACTERISTIC CalWord \"\"\n"));
        assert!(!updated.contains("/begin CHARACTERISTIC CalBlock"));

        let (unchanged, removed) =
            A2lGenerator::remove_variables(content, &["NoSuchVar".to_string()]).unwrap();
        assert_eq!(removed, 0);
        assert_eq!(unchanged, content);
    }
}
