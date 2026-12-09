use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const MAX_ARRAY_EXPAND: usize = 1000;
pub const MAX_NESTING_DEPTH: usize = 50;

pub struct BitfieldGroup {
    pub container_offset: usize,
    pub container_size: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub address: u64,
    pub size: usize,
    pub type_name: String,
    pub type_info: TypeInfo,
}

impl Variable {
    pub fn new(
        name: String,
        address: u64,
        size: usize,
        type_name: String,
        type_info: TypeInfo,
    ) -> Self {
        Self {
            name,
            address,
            size,
            type_name,
            type_info,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeInfo {
    pub name: String,
    pub size: usize,
    pub encoding: TypeEncoding,
    pub kind: TypeKind,
    pub members: Vec<StructMember>,
    pub variants: Vec<EnumVariant>,
    pub array_dims: Vec<usize>,
    pub pointer_target: Option<Box<TypeInfo>>,
    pub offset: u64,
}

impl TypeInfo {
    pub fn new(name: String, size: usize, encoding: TypeEncoding) -> Self {
        Self {
            name,
            size,
            encoding,
            kind: TypeKind::Primitive,
            members: Vec::new(),
            variants: Vec::new(),
            array_dims: Vec::new(),
            pointer_target: None,
            offset: 0,
        }
    }

    pub fn primitive(name: String, size: usize, encoding: TypeEncoding) -> Self {
        Self {
            name,
            size,
            encoding,
            kind: TypeKind::Primitive,
            members: Vec::new(),
            variants: Vec::new(),
            array_dims: Vec::new(),
            pointer_target: None,
            offset: 0,
        }
    }

    pub fn struct_type(name: String, size: usize, members: Vec<StructMember>, offset: u64) -> Self {
        Self {
            name,
            size,
            encoding: TypeEncoding::Unsigned,
            kind: TypeKind::Struct,
            members,
            variants: Vec::new(),
            array_dims: Vec::new(),
            pointer_target: None,
            offset,
        }
    }

    pub fn union_type(name: String, size: usize, members: Vec<StructMember>, offset: u64) -> Self {
        Self {
            name,
            size,
            encoding: TypeEncoding::Unsigned,
            kind: TypeKind::Union,
            members,
            variants: Vec::new(),
            array_dims: Vec::new(),
            pointer_target: None,
            offset,
        }
    }

    pub fn enum_type(
        name: String,
        size: usize,
        encoding: TypeEncoding,
        variants: Vec<EnumVariant>,
        offset: u64,
    ) -> Self {
        Self {
            name,
            size,
            encoding,
            kind: TypeKind::Enum,
            members: Vec::new(),
            variants,
            array_dims: Vec::new(),
            pointer_target: None,
            offset,
        }
    }

    pub fn array_type(
        name: String,
        size: usize,
        element_type: TypeInfo,
        dims: Vec<usize>,
        offset: u64,
    ) -> Self {
        Self {
            name,
            size,
            encoding: element_type.encoding,
            kind: TypeKind::Array,
            members: Vec::new(),
            variants: Vec::new(),
            array_dims: dims,
            pointer_target: Some(Box::new(element_type)),
            offset,
        }
    }

    pub fn pointer_type(name: String, size: usize, target: TypeInfo, offset: u64) -> Self {
        Self {
            name,
            size,
            encoding: TypeEncoding::Unsigned,
            kind: TypeKind::Pointer,
            members: Vec::new(),
            variants: Vec::new(),
            array_dims: Vec::new(),
            pointer_target: Some(Box::new(target)),
            offset,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TypeKind {
    Primitive,
    Struct,
    Union,
    Enum,
    Array,
    Pointer,
    Typedef,
}

impl std::fmt::Display for TypeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypeKind::Primitive => write!(f, "primitive"),
            TypeKind::Struct => write!(f, "struct"),
            TypeKind::Union => write!(f, "union"),
            TypeKind::Enum => write!(f, "enum"),
            TypeKind::Array => write!(f, "array"),
            TypeKind::Pointer => write!(f, "pointer"),
            TypeKind::Typedef => write!(f, "typedef"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Endianness {
    Little,
    Big,
}

impl Default for Endianness {
    fn default() -> Self {
        Endianness::Little
    }
}

impl Endianness {
    /// A2L 里 BYTE_ORDER 关键字的值：新旧拼写都认，认不出为 None
    pub fn from_byte_order_keyword(keyword: &str) -> Option<Self> {
        match keyword.trim().to_ascii_uppercase().as_str() {
            "MSB_LAST" | "LITTLE_ENDIAN" => Some(Endianness::Little),
            "MSB_FIRST" | "BIG_ENDIAN" => Some(Endianness::Big),
            _ => None,
        }
    }

    /// 写入 A2L 的 BYTE_ORDER 值，统一用旧拼写
    pub fn byte_order_keyword(self) -> &'static str {
        match self {
            Endianness::Little => "MSB_LAST",
            Endianness::Big => "MSB_FIRST",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TypeEncoding {
    #[default]
    Unsigned,
    Signed,
    Float,
}

impl std::fmt::Display for TypeEncoding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypeEncoding::Unsigned => write!(f, "unsigned"),
            TypeEncoding::Signed => write!(f, "signed"),
            TypeEncoding::Float => write!(f, "float"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructMember {
    pub name: String,
    pub offset: usize,
    pub type_name: String,
    pub type_size: usize,
    pub type_offset: Option<u64>,
    pub bit_offset: Option<usize>,
    pub bit_size: Option<usize>,
    pub bit_offset_is_absolute: bool,
}

impl StructMember {
    pub fn new(name: String, offset: usize, type_name: String, type_size: usize) -> Self {
        Self {
            name,
            offset,
            type_name,
            type_size,
            type_offset: None,
            bit_offset: None,
            bit_size: None,
            bit_offset_is_absolute: false,
        }
    }

    pub fn with_type_offset(mut self, type_offset: u64) -> Self {
        self.type_offset = Some(type_offset);
        self
    }

    pub fn with_bitfield(mut self, bit_offset: usize, bit_size: usize, is_absolute: bool) -> Self {
        self.bit_offset = Some(bit_offset);
        self.bit_size = Some(bit_size);
        self.bit_offset_is_absolute = is_absolute;
        self
    }

    pub fn is_bitfield(&self) -> bool {
        self.bit_size.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnumVariant {
    pub name: String,
    pub value: i64,
}

impl EnumVariant {
    pub fn new(name: String, value: i64) -> Self {
        Self { name, value }
    }
}

pub fn infer_a2l_type(size: usize, type_name: &str) -> &'static str {
    let lower = type_name.to_lowercase();

    if lower.contains("float") || lower.contains("double") {
        return match size {
            4 => "FLOAT32_IEEE",
            8 => "FLOAT64_IEEE",
            _ => "FLOAT64_IEEE",
        };
    }

    if lower.contains("u8") || lower.contains("uint8") || lower.contains("char") {
        return "UBYTE";
    }
    if lower.contains("u16") || lower.contains("uint16") || lower.contains("wchar") {
        return "UWORD";
    }
    if lower.contains("u32") || lower.contains("uint32") {
        return "ULONG";
    }
    if lower.contains("u64") || lower.contains("uint64") {
        return "A_UINT64";
    }

    if lower.contains("i8") || lower.contains("int8") || lower.contains("sbyte") {
        return "SBYTE";
    }
    if lower.contains("i16") || lower.contains("int16") || lower.contains("short") {
        return "SWORD";
    }
    if lower.contains("i32") || lower.contains("int32") || lower.contains("int") {
        return "SLONG";
    }
    if lower.contains("i64") || lower.contains("int64") {
        return "A_INT64";
    }

    match size {
        1 => "UBYTE",
        2 => "UWORD",
        4 => "ULONG",
        8 => "A_UINT64",
        _ => "UBYTE",
    }
}

pub fn infer_a2l_type_from_encoding(size: usize, encoding: TypeEncoding) -> &'static str {
    match (size, encoding) {
        (1, TypeEncoding::Unsigned) => "UBYTE",
        (1, TypeEncoding::Signed) => "SBYTE",
        (2, TypeEncoding::Unsigned) => "UWORD",
        (2, TypeEncoding::Signed) => "SWORD",
        (4, TypeEncoding::Unsigned) => "ULONG",
        (4, TypeEncoding::Signed) => "SLONG",
        (4, TypeEncoding::Float) => "FLOAT32_IEEE",
        (8, TypeEncoding::Unsigned) => "A_UINT64",
        (8, TypeEncoding::Signed) => "A_INT64",
        (8, TypeEncoding::Float) => "FLOAT64_IEEE",
        _ => "UBYTE",
    }
}

/// 变量名字典序里一个字符的级别：`_` < `.` < 数字 < 字母（不分大小写）。
/// 其余字符排在后面，按码点
fn identifier_rank(c: char) -> u32 {
    match c {
        '_' => 0,
        '.' => 1,
        '0'..='9' => 2 + (c as u32 - '0' as u32),
        'A'..='Z' => 12 + (c as u32 - 'A' as u32),
        'a'..='z' => 12 + (c as u32 - 'a' as u32),
        _ => 1000 + c as u32,
    }
}

/// 变量名的字典序：`_` < `.` < 数字 < 字母（不分大小写），只有大小写不同的地方小写在前。
///
/// 规则取自 ICU 根排序对 ASCII 标识符的顺序，和界面原先用 `localeCompare` 排出来的结果一致
/// （和机器的 locale 无关）。Rust 标准库没有带 locale 的排序，字节序又会把小写开头的名字
/// 整体排到最后，所以排序搬到后端时自己定义这一套。
/// `[A-Za-z0-9_.]` 以外的字符排在后面，按码点比较
pub fn cmp_identifier(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let mut ia = a.chars();
    let mut ib = b.chars();
    loop {
        let (ca, cb) = match (ia.next(), ib.next()) {
            (Some(ca), Some(cb)) => (ca, cb),
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        };
        let by_rank = identifier_rank(ca).cmp(&identifier_rank(cb));
        if by_rank != Ordering::Equal {
            return by_rank;
        }
    }

    // 走到这里两个名字只有大小写不同：第一处大小写不同的位置上，小写的在前
    for (ca, cb) in a.chars().zip(b.chars()) {
        let a_lower = ca.is_ascii_lowercase();
        let b_lower = cb.is_ascii_lowercase();
        if a_lower != b_lower {
            return if a_lower {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
    }
    Ordering::Equal
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2lEntry {
    pub full_name: String,
    pub address: u64,
    pub size: usize,
    pub a2l_type: String,
    pub type_name: String,
    pub bit_offset: Option<usize>,
    pub bit_size: Option<usize>,
    pub bit_offset_is_absolute: bool,
    pub array_index: Option<Vec<usize>>,
    pub symbol_link_name: Option<String>,
    pub symbol_link_offset: Option<u64>,
}

impl A2lEntry {
    pub fn new(
        full_name: String,
        address: u64,
        size: usize,
        a2l_type: String,
        type_name: String,
    ) -> Self {
        Self {
            full_name,
            address,
            size,
            a2l_type,
            type_name,
            bit_offset: None,
            bit_size: None,
            bit_offset_is_absolute: false,
            array_index: None,
            symbol_link_name: None,
            symbol_link_offset: None,
        }
    }

    pub fn with_bitfield(mut self, bit_offset: usize, bit_size: usize) -> Self {
        self.bit_offset = Some(bit_offset);
        self.bit_size = Some(bit_size);
        self
    }

    pub fn with_bitfield_absolute(mut self, bit_offset: usize, bit_size: usize) -> Self {
        self.bit_offset = Some(bit_offset);
        self.bit_size = Some(bit_size);
        self.bit_offset_is_absolute = true;
        self
    }

    pub fn is_bitfield(&self) -> bool {
        self.bit_size.is_some()
    }

    pub fn with_array_index(mut self, index: Vec<usize>) -> Self {
        self.array_index = Some(index);
        self
    }

    pub fn with_symbol_link(mut self, name: String, offset: u64) -> Self {
        self.symbol_link_name = Some(name);
        self.symbol_link_offset = Some(offset);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2lEntryStore {
    pub entries: Vec<A2lEntry>,
    pub name_index: HashMap<String, usize>,
}

impl A2lEntryStore {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            name_index: HashMap::new(),
        }
    }

    pub fn add(&mut self, entry: A2lEntry) {
        let idx = self.entries.len();
        self.name_index.insert(entry.full_name.clone(), idx);
        self.entries.push(entry);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get_by_name(&self, name: &str) -> Option<&A2lEntry> {
        self.name_index.get(name).map(|&idx| &self.entries[idx])
    }

    pub fn search(&self, query: &str) -> Vec<&A2lEntry> {
        let query_lower = query.to_lowercase();
        self.entries
            .iter()
            .filter(|e| e.full_name.to_lowercase().contains(&query_lower))
            .collect()
    }
}

impl Default for A2lEntryStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_order_keyword_accepts_both_spellings() {
        assert_eq!(
            Endianness::from_byte_order_keyword("MSB_LAST"),
            Some(Endianness::Little)
        );
        assert_eq!(
            Endianness::from_byte_order_keyword("LITTLE_ENDIAN"),
            Some(Endianness::Little)
        );
        assert_eq!(
            Endianness::from_byte_order_keyword("msb_first"),
            Some(Endianness::Big)
        );
        assert_eq!(
            Endianness::from_byte_order_keyword("BIG_ENDIAN"),
            Some(Endianness::Big)
        );
        assert_eq!(Endianness::from_byte_order_keyword("FOO"), None);
    }

    #[test]
    fn byte_order_is_written_with_legacy_spelling() {
        assert_eq!(Endianness::Little.byte_order_keyword(), "MSB_LAST");
        assert_eq!(Endianness::Big.byte_order_keyword(), "MSB_FIRST");
    }

    #[test]
    fn identifier_order_matches_ui_collation_for_ascii_names() {
        // 期望顺序是界面 localeCompare 给出的结果：不分大小写，`_` 在最前、`.` 其次、再次数字
        let mut names = vec![
            "vAbs",
            "BrkRun_Dist_F1",
            "Brk_5ms.CtrlOut",
            "a1x",
            "Brk1s_SensorA",
            "_0_.errm",
            "_1_.a",
            "a.b",
            "a_b",
            "a0b",
            "ABC",
            "aBc",
            "Abc",
            "abc",
            "Vel_Dist.Conv",
            "v1",
            "v1x",
            "v2",
            "v10",
            "Zeta",
            "zebra",
            "_",
        ];
        names.sort_by(|a, b| cmp_identifier(a, b));
        assert_eq!(
            names,
            vec![
                "_",
                "_0_.errm",
                "_1_.a",
                "a_b",
                "a.b",
                "a0b",
                "a1x",
                "abc",
                "aBc",
                "Abc",
                "ABC",
                "Brk_5ms.CtrlOut",
                "Brk1s_SensorA",
                "BrkRun_Dist_F1",
                "v1",
                "v10",
                "v1x",
                "v2",
                "vAbs",
                "Vel_Dist.Conv",
                "zebra",
                "Zeta",
            ]
        );
    }

    #[test]
    fn identifier_order_puts_other_characters_after_ascii_by_code_point() {
        use std::cmp::Ordering;

        assert_eq!(cmp_identifier("zzz", "ä"), Ordering::Less);
        assert_eq!(cmp_identifier("ä", "ö"), Ordering::Less);
        assert_eq!(cmp_identifier("a-b", "a.b"), Ordering::Greater);
    }

    #[test]
    fn identifier_order_equality_and_prefix() {
        use std::cmp::Ordering;

        assert_eq!(cmp_identifier("vAbs", "vAbs"), Ordering::Equal);
        assert_eq!(cmp_identifier("abc", "abcd"), Ordering::Less);
        assert_eq!(cmp_identifier("abcd", "abc"), Ordering::Greater);
    }

    #[test]
    fn endianness_serializes_as_lowercase() {
        // 前端和 Tauri 命令参数都用 little / big
        assert_eq!(
            serde_json::to_string(&Endianness::Big).unwrap(),
            "\"big\""
        );
        assert_eq!(
            serde_json::from_str::<Endianness>("\"little\"").unwrap(),
            Endianness::Little
        );
    }
}
