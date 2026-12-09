#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

pub mod a2l;
pub mod data_package;
pub mod dwarf;
pub mod elf;
pub mod types;

pub use a2l::{
    A2lEntryInfo, A2lGenerator, A2lParser, A2lVariable, AppendResult, CompuMethod,
    CompuMethodType, ExportKind, ParsedA2l, PreviewResult, SaveResult, TabIntpPair, TabVerbPair,
    VariableChanges, VariableEdit,
};
pub use data_package::{DataPackage, PackageMeta, StaleProbe};
pub use dwarf::{analyze_variables_with_dwarf, DwarfParser};
pub use elf::{DwarfStats, ElfParser, GenerationProfile};
pub use types::{
    cmp_identifier, infer_a2l_type, infer_a2l_type_from_encoding, A2lEntry, A2lEntryStore,
    BitfieldGroup, Endianness, EnumVariant, StructMember, TypeEncoding, TypeInfo, TypeKind,
    Variable, MAX_ARRAY_EXPAND, MAX_NESTING_DEPTH,
};
