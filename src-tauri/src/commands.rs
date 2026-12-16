use a2l_editor::{
    cmp_identifier, A2lEntry, A2lEntryInfo, A2lEntryStore, A2lGenerator, A2lParser, A2lVariable,
    CompuMethod, CompuMethodType, DataPackage, ElfParser, Endianness, ExportKind, PackageMeta,
    PreviewResult, SaveResult, StaleProbe, TabIntpPair, TabVerbPair, VariableChanges, VariableEdit,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::State;

fn read_a2l_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取 A2L 文件失败: {}", e))?;
    match String::from_utf8(bytes) {
        Ok(s) => Ok(s),
        Err(err) => {
            eprintln!(
                "警告: A2L 文件包含非 UTF-8 字节，已使用容错解码: {}",
                path.display()
            );
            Ok(String::from_utf8_lossy(err.as_bytes()).into_owned())
        }
    }
}

/// 重新读取 A2L 并刷新状态里的变量和转换规则，返回变量数。
/// 两份缓存总是一起更新，保证界面读到的变量和规则一致
fn reload_a2l_state(a2l_path: &Path, state: &mut AppState) -> Result<usize, String> {
    let parsed = A2lParser::parse_a2l(&read_a2l_file(a2l_path)?);

    // 每条规则被多少变量引用
    let mut ref_counts: HashMap<String, usize> = HashMap::new();
    for name in parsed.variables.iter().filter_map(|v| v.compu_method.as_deref()) {
        *ref_counts.entry(name.to_string()).or_insert(0) += 1;
    }

    state.a2l_names = parsed.variables.iter().map(|v| v.name.clone()).collect();
    // 名字 → 在 a2l_variables 里的位置，按名字取详情时用；重名时取第一个
    let mut index = HashMap::with_capacity(parsed.variables.len());
    for (i, v) in parsed.variables.iter().enumerate() {
        index.entry(v.name.clone()).or_insert(i);
    }
    state.a2l_index = index;
    state.compu_methods = parsed.compu_methods;
    state.compu_ref_counts = ref_counts;
    state.tab_ref_pairs = parsed.tab_ref_pairs;
    state.a2l_byte_order_default = parsed.byte_order_default;
    state.a2l_variables = parsed.variables;
    Ok(state.a2l_variables.len())
}

fn parse_query_anchors(query: &str) -> (&str, bool, bool) {
    let mut starts = false;
    let mut ends = false;
    let mut q = query;
    if q.starts_with('^') {
        starts = true;
        q = &q[1..];
    }
    if q.ends_with('$') {
        ends = true;
        q = &q[..q.len().saturating_sub(1)];
    }
    (q, starts, ends)
}

fn match_name(name_lower: &str, q: &str, starts: bool, ends: bool) -> bool {
    if q.is_empty() {
        return true;
    }
    if starts && ends {
        name_lower == q
    } else if starts {
        name_lower.starts_with(q)
    } else if ends {
        name_lower.ends_with(q)
    } else {
        name_lower.contains(q)
    }
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let mut ia = 0;
    let mut ib = 0;
    while ia < a_bytes.len() && ib < b_bytes.len() {
        let ca = a_bytes[ia];
        let cb = b_bytes[ib];
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let mut na: u64 = 0;
            while ia < a_bytes.len() && a_bytes[ia].is_ascii_digit() {
                na = na * 10 + (a_bytes[ia] - b'0') as u64;
                ia += 1;
            }
            let mut nb: u64 = 0;
            while ib < b_bytes.len() && b_bytes[ib].is_ascii_digit() {
                nb = nb * 10 + (b_bytes[ib] - b'0') as u64;
                ib += 1;
            }
            match na.cmp(&nb) {
                Ordering::Equal => continue,
                other => return other,
            }
        } else {
            match ca.cmp(&cb) {
                Ordering::Equal => {}
                other => return other,
            }
            ia += 1;
            ib += 1;
        }
    }
    (a_bytes.len() - ia).cmp(&(b_bytes.len() - ib))
}

fn endianness_label(endianness: Endianness) -> &'static str {
    match endianness {
        Endianness::Little => "小端",
        Endianness::Big => "大端",
    }
}

#[derive(Default)]
pub struct AppState {
    pub store: Option<A2lEntryStore>,
    pub elf_path: Option<PathBuf>,
    pub a2l_path: Option<PathBuf>,
    pub a2l_names: HashSet<String>,
    pub a2l_variables: Vec<A2lVariable>,
    /// 变量名 → 在 a2l_variables 里的位置
    pub a2l_index: HashMap<String, usize>,
    /// 当前 A2L 里受支持的转换规则；加载和每次保存后随变量一起刷新
    pub compu_methods: Vec<CompuMethod>,
    /// 每条规则被多少变量引用
    pub compu_ref_counts: HashMap<String, usize>,
    /// 引用式文字表/插值表的真实项数：规则名 → 项数
    pub tab_ref_pairs: HashMap<String, usize>,
    /// ELF 的字节序：生成数据包时记在 meta 里，加载时读出；没加载 ELF 时为 None。
    /// 没记录的旧数据包打不开，会引导重新生成
    pub elf_endianness: Option<Endianness>,
    /// A2L 模块级声明的默认字节序（MOD_COMMON 里的 BYTE_ORDER）；没声明为 None
    pub a2l_byte_order_default: Option<Endianness>,
}

impl AppState {
    /// 新写进 A2L 的变量用的字节序：先看 ELF，拿不到时按 A2L 声明的默认，都没有按小端
    fn endianness_for_new_variables(&self) -> Endianness {
        self.elf_endianness
            .or(self.a2l_byte_order_default)
            .unwrap_or(Endianness::Little)
    }

    /// A2L 声明的默认字节序和 ELF 不一致时的提示；没同时加载或不冲突时为 None。
    /// 只提示不改动：文件里手写的、没写 BYTE_ORDER 的变量，测量工具是按 A2L 的默认读的
    fn byte_order_mismatch(&self) -> Option<String> {
        let elf = self.elf_endianness?;
        let a2l = self.a2l_byte_order_default?;
        if elf == a2l {
            return None;
        }
        Some(format!(
            "A2L 默认字节序（{}）与 ELF（{}）不一致，请确认 A2L 没有选错",
            endianness_label(a2l),
            endianness_label(elf)
        ))
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LoadResult {
    Ok {
        meta: PackageMetaInfo,
        entry_count: usize,
        /// A2L 已加载且声明的默认字节序与这个 ELF 不一致时的提示
        byte_order_mismatch: Option<String>,
    },
    /// 缓存过期（版本不符 / ELF 已修改 / 旧 schema），携带重新生成所需信息
    Stale {
        reason: String,
        /// 重新生成该用的 ELF：打开的是 ELF 时就是它（不管文件还在不在），
        /// 打开的是数据包时是包里记录的路径
        elf_path: Option<String>,
        elf_exists: bool,
    },
}

/// 由探测结果构建返回给前端的过期信息
fn stale_load_result(
    package_path: &Path,
    stale: &StaleProbe,
    elf_hint: Option<&Path>,
) -> LoadResult {
    // 按 ELF 打开时用它重新生成，不看包里记的老位置；直接打开数据包时才用包里记的路径
    let elf_path = stale.recover_elf(package_path, elf_hint);
    let elf_exists = elf_path
        .as_deref()
        .map(|p| Path::new(p).is_file())
        .unwrap_or(false);

    // 版本号对得上的过期包，只可能是没记 ELF 字节序的旧包
    let reason = if stale.missing_byte_order {
        "数据包没有记录 ELF 的字节序，请重新生成".to_string()
    } else {
        match (&stale.parser_version, stale.elf_mtime_mismatch) {
            (Some(_), true) => "ELF 已修改，与数据包不匹配，请重新生成缓存".to_string(),
            (Some(version), false) => format!(
                "数据包由解析器版本 {} 生成，当前版本为 {}，请重新生成",
                version,
                DataPackage::parser_version()
            ),
            (None, _) => "数据包版本过旧（无法读取版本信息），请重新生成".to_string(),
        }
    };

    LoadResult::Stale {
        reason,
        elf_path,
        elf_exists,
    }
}

#[derive(Serialize, Clone)]
pub struct PackageMetaInfo {
    pub file_name: String,
    pub elf_path: Option<String>,
    pub entry_count: usize,
    pub created_at: i64,
}

impl From<PackageMeta> for PackageMetaInfo {
    fn from(meta: PackageMeta) -> Self {
        PackageMetaInfo {
            file_name: meta.file_name,
            elf_path: meta.elf_path,
            entry_count: meta.entry_count,
            created_at: meta.created_at,
        }
    }
}

#[derive(Serialize)]
pub struct A2lLoadResult {
    pub path: String,
    pub variable_count: usize,
    pub existing_names: Vec<String>,
    /// ELF 已加载且 A2L 声明的默认字节序与它不一致时的提示
    pub byte_order_mismatch: Option<String>,
}

#[derive(Serialize)]
pub struct ExportResult {
    pub added: usize,
    pub skipped: usize,
    pub existing: usize,
}

#[derive(Serialize, Deserialize)]
pub struct EntryInfo {
    pub index: usize,
    pub full_name: String,
    pub address: u64,
    pub size: usize,
    pub a2l_type: String,
    pub type_name: String,
    pub bit_offset: Option<usize>,
    pub bit_size: Option<usize>,
    pub symbol_link: Option<String>,
}

impl From<(usize, &A2lEntry)> for EntryInfo {
    fn from((index, entry): (usize, &A2lEntry)) -> Self {
        EntryInfo {
            index,
            full_name: entry.full_name.clone(),
            address: entry.address,
            size: entry.size,
            a2l_type: entry.a2l_type.clone(),
            type_name: entry.type_name.clone(),
            bit_offset: entry.bit_offset,
            bit_size: entry.bit_size,
            symbol_link: None,
        }
    }
}

#[derive(Serialize)]
pub struct VariableInfo {
    pub name: String,
    pub address: Option<String>,
    pub data_type: String,
    pub var_type: String,
    pub bit_mask: Option<String>,
    pub compu_method: Option<String>,
    pub symbol_link: Option<String>,
    pub f: Option<f64>,
    pub offset: Option<f64>,
    pub unit: Option<String>,
    pub compu_type: Option<String>,
    pub compu_pair_count: Option<usize>,
    /// 当前生效的字节序：变量块里显式写的优先，其次 A2L 模块级默认，都没有按小端
    pub byte_order: Endianness,
    /// 字节序是否显式写在变量块里；false 表示跟着 A2L 的默认
    pub byte_order_explicit: bool,
}

impl VariableInfo {
    fn new(var: &A2lVariable, byte_order_default: Option<Endianness>) -> Self {
        VariableInfo {
            name: var.name.clone(),
            address: var.address.clone(),
            data_type: var.data_type.clone(),
            var_type: var.var_type.clone(),
            bit_mask: var.bit_mask.clone(),
            compu_method: var.compu_method.clone(),
            symbol_link: var.symbol_link.clone(),
            f: var.f,
            offset: var.offset,
            unit: var.unit.clone(),
            compu_type: var.compu_type.clone(),
            compu_pair_count: var.compu_pair_count,
            byte_order: var
                .byte_order
                .or(byte_order_default)
                .unwrap_or(Endianness::Little),
            byte_order_explicit: var.byte_order.is_some(),
        }
    }
}

#[tauri::command]
pub fn load_elf(path: String, state: State<Mutex<AppState>>) -> Result<LoadResult, String> {
    let elf_path = PathBuf::from(&path);
    let mut state = state.lock().map_err(|e| e.to_string())?;
    state.elf_path = Some(elf_path.clone());

    if DataPackage::exists(&elf_path) {
        load_from_package_internal(&elf_path, &mut state)
    } else {
        Err("数据包不存在，请先生成".to_string())
    }
}

fn load_from_package_internal(
    elf_path: &PathBuf,
    state: &mut AppState,
) -> Result<LoadResult, String> {
    let pkg = match DataPackage::open(elf_path) {
        Ok(pkg) => pkg,
        Err(e) => {
            // 打开失败时探测是否为"缓存过期"，是则返回恢复信息引导前端重新生成
            let package_path = DataPackage::get_package_path(elf_path);
            if let Some(stale) = DataPackage::probe_stale(&package_path, Some(elf_path)) {
                return Ok(stale_load_result(&package_path, &stale, Some(elf_path)));
            }
            return Err(format!("无法打开数据包: {}", e));
        }
    };
    let (meta, store) = pkg
        .load_all()
        .map_err(|e| format!("无法加载数据包: {}", e))?;
    let entry_count = store.len();

    state.store = Some(store);
    state.elf_endianness = meta.byte_order;

    Ok(LoadResult::Ok {
        meta: PackageMetaInfo::from(meta),
        entry_count,
        byte_order_mismatch: state.byte_order_mismatch(),
    })
}

#[tauri::command]
pub fn load_package(path: String, state: State<Mutex<AppState>>) -> Result<LoadResult, String> {
    let package_path = PathBuf::from(&path);
    let mut state = state.lock().map_err(|e| e.to_string())?;

    let pkg = match DataPackage::open_path(&package_path) {
        Ok(pkg) => pkg,
        Err(e) => {
            // 版本校验失败时探测过期信息，供前端引导重新生成
            if let Some(stale) = DataPackage::probe_stale(&package_path, None) {
                return Ok(stale_load_result(&package_path, &stale, None));
            }
            return Err(format!("无法打开数据包: {}", e));
        }
    };
    let (meta, store) = pkg
        .load_all()
        .map_err(|e| format!("无法加载数据包: {}", e))?;
    let entry_count = store.len();

    state.elf_path = meta.elf_path.as_ref().map(|p| PathBuf::from(p));
    state.store = Some(store);
    state.elf_endianness = meta.byte_order;

    Ok(LoadResult::Ok {
        meta: PackageMetaInfo::from(meta),
        entry_count,
        byte_order_mismatch: state.byte_order_mismatch(),
    })
}

/// 启动参数 --package / --a2l（或环境变量 A2L_TEST_PACKAGE / A2L_TEST_A2L）指定的文件。
/// 后端启动时就拿到了，但那时页面还没开始监听事件，发出去会丢；所以由页面就绪后来取，只给一次
#[derive(Default, Serialize)]
pub struct AutoLoadFiles {
    pub package: Option<String>,
    pub a2l: Option<String>,
}

#[tauri::command]
pub fn take_auto_load_files(pending: State<Mutex<AutoLoadFiles>>) -> Result<AutoLoadFiles, String> {
    let mut pending = pending.lock().map_err(|e| e.to_string())?;
    Ok(std::mem::take(&mut *pending))
}

#[derive(Serialize)]
pub struct GenerateResult {
    pub meta: PackageMetaInfo,
    /// A2L 已加载且声明的默认字节序与这个 ELF 不一致时的提示
    pub byte_order_mismatch: Option<String>,
}

#[tauri::command]
pub fn generate_package(
    elf_path: String,
    output_path: Option<String>,
    state: State<Mutex<AppState>>,
) -> Result<GenerateResult, String> {
    // 生成前先清空旧条目（生成失败时也不再提供过期数据），解析期间不占用状态锁
    {
        let mut state = state.lock().map_err(|e| e.to_string())?;
        state.store = None;
    }

    let elf = PathBuf::from(&elf_path);
    let parser = ElfParser::parse_deep(&elf).map_err(|e| format!("解析失败: {}", e))?;
    let store = parser.a2l_entries().ok_or("未找到 A2L 条目")?.clone();

    let mut pkg = if let Some(ref output) = output_path {
        DataPackage::create_at(&PathBuf::from(output), &elf)
            .map_err(|e| format!("创建数据包失败: {}", e))?
    } else {
        DataPackage::create(&elf).map_err(|e| format!("创建数据包失败: {}", e))?
    };

    pkg.save_entries(&store)
        .map_err(|e| format!("保存数据包失败: {}", e))?;
    let meta = pkg
        .get_meta()
        .map_err(|e| format!("读取元信息失败: {}", e))?;

    let mut state = state.lock().map_err(|e| e.to_string())?;
    state.store = Some(store);
    state.elf_path = Some(elf);
    state.elf_endianness = meta.byte_order;

    Ok(GenerateResult {
        meta: PackageMetaInfo::from(meta),
        byte_order_mismatch: state.byte_order_mismatch(),
    })
}

#[tauri::command]
pub fn load_a2l(path: String, state: State<Mutex<AppState>>) -> Result<A2lLoadResult, String> {
    let a2l_path = PathBuf::from(&path);

    let mut state = state.lock().map_err(|e| e.to_string())?;
    state.a2l_path = Some(a2l_path.clone());
    let variable_count = reload_a2l_state(&a2l_path, &mut state)?;
    let existing_names: Vec<String> = state.a2l_variables.iter().map(|v| v.name.clone()).collect();

    Ok(A2lLoadResult {
        path: path.clone(),
        variable_count,
        existing_names,
        byte_order_mismatch: state.byte_order_mismatch(),
    })
}

#[tauri::command]
pub fn search_elf_entries(
    query: String,
    offset: usize,
    limit: usize,
    sort_field: Option<String>,
    sort_order: Option<String>,
    natural_sort: Option<bool>,
    state: State<Mutex<AppState>>,
) -> Result<Vec<EntryInfo>, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    let store = state.store.as_ref().ok_or("未加载 ELF 文件")?;

    let field = sort_field.as_deref().unwrap_or("name");
    let order = sort_order.as_deref().unwrap_or("asc");
    let use_natural = natural_sort.unwrap_or(false);

    let (q, starts, ends) = parse_query_anchors(&query);
    let q_lower = q.to_lowercase();

    let mut entries: Vec<(usize, &A2lEntry)> = if q.is_empty() {
        store.entries.iter().enumerate().collect()
    } else {
        store
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let name_lower = e.full_name.to_lowercase();
                match_name(&name_lower, &q_lower, starts, ends)
            })
            .collect()
    };

    entries.sort_by(|a, b| {
        let cmp = match field {
            "address" => a.1.address.cmp(&b.1.address),
            _ => if use_natural {
                natural_cmp(&a.1.full_name, &b.1.full_name)
            } else {
                a.1.full_name.cmp(&b.1.full_name)
            },
        };
        if order == "desc" {
            cmp.reverse()
        } else {
            cmp
        }
    });

    let result: Vec<EntryInfo> = entries
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(i, e)| EntryInfo::from((i, e)))
        .collect();

    Ok(result)
}

#[tauri::command]
pub fn get_elf_count(state: State<Mutex<AppState>>) -> Result<usize, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    Ok(state.store.as_ref().map(|s| s.len()).unwrap_or(0))
}

#[tauri::command]
pub fn search_elf_count(query: String, state: State<Mutex<AppState>>) -> Result<usize, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    let store = state.store.as_ref().ok_or("未加载 ELF 文件")?;
    let (q, starts, ends) = parse_query_anchors(&query);
    let count = if q.is_empty() {
        store.entries.len()
    } else {
        let q_lower = q.to_lowercase();
        store
            .entries
            .iter()
            .filter(|e| {
                let name_lower = e.full_name.to_lowercase();
                match_name(&name_lower, &q_lower, starts, ends)
            })
            .count()
    };
    Ok(count)
}

#[derive(Deserialize)]
pub struct SortKeyInput {
    pub field: String,
    pub order: String,
}

/// 按搜索词筛出的变量，保持文件顺序。搜索规则和 ELF 一样：不分大小写，`^` 前缀、`$` 后缀
fn match_a2l_variables<'a>(variables: &'a [A2lVariable], query: &str) -> Vec<&'a A2lVariable> {
    let (q, starts, ends) = parse_query_anchors(query);
    if q.is_empty() {
        return variables.iter().collect();
    }
    let q_lower = q.to_lowercase();
    variables
        .iter()
        .filter(|v| match_name(&v.name.to_lowercase(), &q_lower, starts, ends))
        .collect()
}

/// 按地址排序用的数值，和界面原来的 parseAddress 一致：没有地址、或开头不是十六进制数字时按 0
fn address_sort_key(address: &Option<String>) -> u64 {
    let text = address.as_deref().unwrap_or("");
    let text = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    // 只取开头的十六进制数字
    let hex: String = text.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u64::from_str_radix(&hex, 16).unwrap_or(0)
}

#[tauri::command]
pub fn search_a2l_variables(
    query: String,
    offset: usize,
    limit: usize,
    sort: Option<Vec<SortKeyInput>>,
    natural_sort: Option<bool>,
    state: State<Mutex<AppState>>,
) -> Result<Vec<VariableInfo>, String> {
    use std::cmp::Ordering;

    let state = state.lock().map_err(|e| e.to_string())?;
    let byte_order_default = state.a2l_byte_order_default;

    let mut variables = match_a2l_variables(&state.a2l_variables, &query);

    // 界面按排序键取一窗结果，所以要先排好再截取。不传排序键时保持文件顺序
    if let Some(keys) = sort.filter(|keys| !keys.is_empty()) {
        let use_natural = natural_sort.unwrap_or(false);
        variables.sort_by(|a, b| {
            for key in &keys {
                // 自然序只对名字有意义
                let cmp = match key.field.as_str() {
                    "address" => address_sort_key(&a.address).cmp(&address_sort_key(&b.address)),
                    _ if use_natural => natural_cmp(&a.name, &b.name),
                    _ => cmp_identifier(&a.name, &b.name),
                };
                if cmp != Ordering::Equal {
                    return if key.order == "desc" {
                        cmp.reverse()
                    } else {
                        cmp
                    };
                }
            }
            Ordering::Equal
        });
    }

    Ok(variables
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|v| VariableInfo::new(v, byte_order_default))
        .collect())
}

#[tauri::command]
pub fn search_a2l_count(query: String, state: State<Mutex<AppState>>) -> Result<usize, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    Ok(match_a2l_variables(&state.a2l_variables, &query).len())
}

/// 文件里现有的全部变量名。界面靠它判断一个名字在不在 A2L 里（添加对话框的重名校验、
/// ELF 列表的置灰标记），每次写操作之后重新取，不和文件走样；只回名字，不带详情
#[tauri::command]
pub fn get_a2l_names(state: State<Mutex<AppState>>) -> Result<Vec<String>, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    Ok(state.a2l_variables.iter().map(|v| v.name.clone()).collect())
}

/// 按名字取变量详情，给界面的编辑区、批量设置、复制地址用；文件里没有的名字不出现在结果里
#[tauri::command]
pub fn get_a2l_variables(
    names: Vec<String>,
    state: State<Mutex<AppState>>,
) -> Result<Vec<VariableInfo>, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    let byte_order_default = state.a2l_byte_order_default;
    Ok(names
        .iter()
        .filter_map(|name| state.a2l_index.get(name).copied())
        .filter_map(|i| state.a2l_variables.get(i))
        .map(|v| VariableInfo::new(v, byte_order_default))
        .collect())
}

#[tauri::command]
pub fn export_entries(
    indices: Vec<usize>,
    mode: String,
    state: State<Mutex<AppState>>,
) -> Result<ExportResult, String> {
    let mut state = state.lock().map_err(|e| e.to_string())?;

    let a2l_path = state
        .a2l_path
        .as_ref()
        .ok_or("未选择目标 A2L 文件")?
        .clone();
    let store = state.store.as_ref().ok_or("未加载 ELF 文件")?;

    let entries: Vec<A2lEntry> = indices
        .iter()
        .filter_map(|&i| store.entries.get(i).cloned())
        .collect();

    if entries.is_empty() {
        return Err("没有选中任何条目".to_string());
    }

    let export_kind = match mode.as_str() {
        "measurement" => ExportKind::Measurement,
        "characteristic" => ExportKind::Characteristic,
        _ => return Err("无效的导出模式".to_string()),
    };

    // 导出的变量按 ELF 的字节序写，每个都显式带 BYTE_ORDER
    let endianness = state.endianness_for_new_variables();

    let result = A2lGenerator::append_to_file(&entries, &a2l_path, export_kind, endianness)
        .map_err(|e| format!("导出失败: {}", e))?;

    // 重新加载 A2L
    reload_a2l_state(&a2l_path, &mut state)?;

    Ok(ExportResult {
        added: result.added,
        skipped: result.skipped,
        existing: result.existing,
    })
}

#[tauri::command]
pub fn delete_variables(
    names: Vec<String>,
    state: State<Mutex<AppState>>,
) -> Result<usize, String> {
    let mut state = state.lock().map_err(|e| e.to_string())?;

    let a2l_path = state.a2l_path.as_ref().ok_or("未选择目标 A2L 文件")?;

    if names.is_empty() {
        return Err("没有选中任何变量".to_string());
    }

    let content = read_a2l_file(a2l_path)?;
    // 返回真正删掉的块数：文件里没有的名字不算
    let (new_content, deleted_count) = A2lGenerator::remove_variables(&content, &names)
        .map_err(|e| format!("删除变量失败: {}", e))?;

    std::fs::write(a2l_path, new_content).map_err(|e| format!("写入 A2L 文件失败: {}", e))?;

    // 重新加载 A2L
    let a2l_path = a2l_path.clone();
    reload_a2l_state(&a2l_path, &mut state)?;

    Ok(deleted_count)
}

#[derive(Serialize, Deserialize)]
pub struct VariableEditInput {
    pub action: String,
    pub original_name: String,
    pub name: Option<String>,
    pub address: Option<String>,
    pub data_type: Option<String>,
    pub var_type: Option<String>,
    pub bit_mask: Option<String>,
    pub byte_order: Option<Endianness>,
    pub compu_method: Option<String>,
    pub f: Option<f64>,
    pub offset: Option<f64>,
    pub unit: Option<String>,
    pub symbol_link: Option<String>,
    pub entry: Option<EntryInfo>,
    pub export_mode: Option<String>,
}

#[tauri::command]
pub fn save_a2l_changes(
    edits: Vec<VariableEditInput>,
    state: State<Mutex<AppState>>,
) -> Result<SaveResult, String> {
    let mut state = state.lock().map_err(|e| e.to_string())?;

    let a2l_path = state.a2l_path.as_ref().ok_or("未选择目标 A2L 文件")?;

    let variable_edits: Vec<VariableEdit> = edits
        .into_iter()
        .map(|e| VariableEdit {
            action: e.action,
            original_name: e.original_name,
            changes: if e.name.is_some()
                || e.address.is_some()
                || e.data_type.is_some()
                || e.var_type.is_some()
                || e.bit_mask.is_some()
                || e.byte_order.is_some()
                || e.compu_method.is_some()
                || e.f.is_some()
                || e.offset.is_some()
                || e.unit.is_some()
                || e.symbol_link.is_some()
            {
                Some(VariableChanges {
                    name: e.name,
                    address: e.address,
                    data_type: e.data_type,
                    var_type: e.var_type,
                    bit_mask: e.bit_mask,
                    byte_order: e.byte_order,
                    compu_method: e.compu_method,
                    f: e.f,
                    offset: e.offset,
                    unit: e.unit,
                    symbol_link: e.symbol_link,
                })
            } else {
                None
            },
            entry: e.entry.map(|info| A2lEntryInfo {
                full_name: info.full_name,
                address: info.address,
                size: info.size,
                a2l_type: info.a2l_type,
                type_name: info.type_name,
                bit_offset: info.bit_offset,
                bit_size: info.bit_size,
                symbol_link: info.symbol_link,
            }),
            export_mode: e.export_mode,
        })
        .collect();

    let content = read_a2l_file(a2l_path)?;

    // 只有新增变量会用到字节序；修改变量时各改各的，不读这个值
    let endianness = state.endianness_for_new_variables();

    let (new_content, result) = A2lGenerator::apply_changes(&content, &variable_edits, endianness)
        .map_err(|e| format!("应用变更失败: {}", e))?;

    std::fs::write(a2l_path, new_content).map_err(|e| format!("写入 A2L 文件失败: {}", e))?;

    let a2l_path = a2l_path.clone();
    reload_a2l_state(&a2l_path, &mut state)?;

    Ok(result)
}

#[derive(Serialize)]
pub struct UpdateAddressResult {
    pub updated: usize,
    pub skipped: usize,
}

#[tauri::command]
pub fn update_a2l_addresses(state: State<Mutex<AppState>>) -> Result<UpdateAddressResult, String> {
    let mut state = state.lock().map_err(|e| e.to_string())?;

    let a2l_path = state.a2l_path.as_ref().ok_or("未选择目标 A2L 文件")?;
    let store = state.store.as_ref().ok_or("未加载 ELF 文件")?;

    if state.a2l_variables.is_empty() {
        return Err("A2L 文件中没有变量".to_string());
    }

    let mut edits: Vec<VariableEdit> = Vec::new();
    let mut updated = 0;
    let mut skipped = 0;

    for var in &state.a2l_variables {
        let entry = store.get_by_name(&var.name).or_else(|| {
            var.symbol_link
                .as_deref()
                .and_then(|name| store.get_by_name(name))
        });

        if let Some(entry) = entry {
            let new_address = format!("0x{:08X}", entry.address);
            edits.push(VariableEdit {
                action: "modify".to_string(),
                original_name: var.name.clone(),
                changes: Some(VariableChanges {
                    name: None,
                    address: Some(new_address),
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
            });
            updated += 1;
        } else {
            skipped += 1;
        }
    }

    if edits.is_empty() {
        return Ok(UpdateAddressResult {
            updated: 0,
            skipped,
        });
    }

    let content = read_a2l_file(a2l_path)?;

    // 这里只有修改地址的改动，用不到字节序
    let (new_content, _) = A2lGenerator::apply_changes(&content, &edits, Endianness::Little)
        .map_err(|e| format!("更新地址失败: {}", e))?;

    std::fs::write(a2l_path, new_content).map_err(|e| format!("写入 A2L 文件失败: {}", e))?;

    let a2l_path = a2l_path.clone();
    reload_a2l_state(&a2l_path, &mut state)?;

    Ok(UpdateAddressResult { updated, skipped })
}

#[derive(Serialize)]
pub struct CompuMethodSummary {
    pub name: String,
    pub conversion_type: String,
    pub summary: String,
    pub unit: String,
    /// 仅线性规则有值
    pub f: Option<f64>,
    pub offset: Option<f64>,
    pub ref_count: usize,
}

#[derive(Serialize, Deserialize)]
pub struct CompuMethodInput {
    pub name: String,
    pub conversion_type: String,
    pub unit: String,
    pub description: String,
    pub f: f64,
    pub offset: f64,
    pub verb_pairs: Vec<TabVerbPairInput>,
    pub default_value: String,
    pub intp_pairs: Vec<TabIntpPairInput>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TabVerbPairInput {
    pub in_val: f64,
    pub verbal: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TabIntpPairInput {
    pub in_val: f64,
    pub out_val: f64,
}

impl From<CompuMethodInput> for CompuMethod {
    fn from(input: CompuMethodInput) -> Self {
        let conversion_type = match input.conversion_type.as_str() {
            "TAB_VERB" => CompuMethodType::TAB_VERB,
            "TAB_INTP" => CompuMethodType::TAB_INTP,
            "IDENTICAL" => CompuMethodType::IDENTICAL,
            _ => CompuMethodType::LINEAR,
        };
        CompuMethod {
            name: input.name,
            conversion_type,
            unit: input.unit,
            description: input.description,
            f: input.f,
            offset: input.offset,
            verb_pairs: input
                .verb_pairs
                .into_iter()
                .map(|p| TabVerbPair {
                    in_val: p.in_val,
                    verbal: p.verbal,
                })
                .collect(),
            default_value: input.default_value,
            intp_pairs: input
                .intp_pairs
                .into_iter()
                .map(|p| TabIntpPair {
                    in_val: p.in_val,
                    out_val: p.out_val,
                })
                .collect(),
        }
    }
}

#[tauri::command]
pub fn list_compu_methods(
    state: State<Mutex<AppState>>,
) -> Result<Vec<CompuMethodSummary>, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    state.a2l_path.as_ref().ok_or("未加载 A2L 文件")?;

    // 规则列表在加载和每次保存时已经随变量一起解析好，这里直接读缓存
    let summaries: Vec<CompuMethodSummary> = state
        .compu_methods
        .iter()
        .map(|m| {
            let is_linear = m.conversion_type == CompuMethodType::LINEAR;
            // 引用式的表，项数在别处的表块里
            let summary = match (state.tab_ref_pairs.get(&m.name), &m.conversion_type) {
                (Some(pairs), CompuMethodType::TAB_VERB) => format!("{} 项文字表", pairs),
                (Some(pairs), CompuMethodType::TAB_INTP) => format!("{} 项插值表", pairs),
                _ => m.summary(),
            };
            CompuMethodSummary {
                name: m.name.clone(),
                conversion_type: m.conversion_type.to_string(),
                summary,
                unit: m.unit.clone(),
                f: is_linear.then_some(m.f),
                offset: is_linear.then_some(m.offset),
                ref_count: state.compu_ref_counts.get(&m.name).copied().unwrap_or(0),
            }
        })
        .collect();

    Ok(summaries)
}

#[tauri::command]
pub fn get_compu_method(
    name: String,
    state: State<Mutex<AppState>>,
) -> Result<CompuMethod, String> {
    let state = state.lock().map_err(|e| e.to_string())?;
    state.a2l_path.as_ref().ok_or("未加载 A2L 文件")?;

    state
        .compu_methods
        .iter()
        .find(|m| m.name == name)
        .cloned()
        .ok_or_else(|| format!("未找到 COMPU_METHOD: {}", name))
}

#[tauri::command]
pub fn save_compu_method_cmd(
    method: CompuMethodInput,
    state: State<Mutex<AppState>>,
) -> Result<(), String> {
    let mut state = state.lock().map_err(|e| e.to_string())?;
    let a2l_path = state.a2l_path.as_ref().ok_or("未加载 A2L 文件")?;
    let content = read_a2l_file(a2l_path)?;

    let cm: CompuMethod = method.into();
    let new_content = A2lParser::save_compu_method(&content, &cm)
        .map_err(|e| format!("保存 COMPU_METHOD 失败: {}", e))?;

    std::fs::write(a2l_path, new_content).map_err(|e| format!("写入 A2L 文件失败: {}", e))?;

    let a2l_path = a2l_path.clone();
    reload_a2l_state(&a2l_path, &mut state)?;

    Ok(())
}

#[tauri::command]
pub fn delete_compu_method_cmd(
    name: String,
    state: State<Mutex<AppState>>,
) -> Result<usize, String> {
    let mut state = state.lock().map_err(|e| e.to_string())?;
    let a2l_path = state.a2l_path.as_ref().ok_or("未加载 A2L 文件")?;
    let content = read_a2l_file(a2l_path)?;

    // 引用数直接从已加载的变量里数，不用再解析整个文件
    let ref_count = state
        .a2l_variables
        .iter()
        .filter(|v| v.compu_method.as_deref() == Some(name.as_str()))
        .count();

    let new_content = A2lParser::delete_compu_method(&content, &name)
        .map_err(|e| format!("删除 COMPU_METHOD 失败: {}", e))?;

    std::fs::write(a2l_path, new_content).map_err(|e| format!("写入 A2L 文件失败: {}", e))?;

    let a2l_path = a2l_path.clone();
    reload_a2l_state(&a2l_path, &mut state)?;

    Ok(ref_count)
}

#[tauri::command]
pub fn preview_compu_method_cmd(
    method: CompuMethodInput,
    raw_values: Vec<f64>,
) -> Result<Vec<PreviewResult>, String> {
    let cm: CompuMethod = method.into();
    let results = A2lParser::preview_compu_method(&cm, &raw_values);
    Ok(results)
}
