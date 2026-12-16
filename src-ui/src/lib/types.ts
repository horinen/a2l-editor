export interface A2lEntry {
  index: number;
  full_name: string;
  address: number;
  size: number;
  a2l_type: string;
  type_name: string;
  bit_offset: number | null;
  bit_size: number | null;
  symbol_link?: string | null;
}

export type Endianness = 'little' | 'big';

export interface A2lVariable {
  name: string;
  address: string | null;
  /** A2L 数据类型关键字。标定变量的取自它所用 RECORD_LAYOUT 的 FNC_VALUES（定义行上写的是布局名），
   *  布局没定义或类型不认识时为空串 */
  data_type: string;
  var_type: 'MEASUREMENT' | 'CHARACTERISTIC';
  bit_mask: string | null;
  compu_method: string | null;
  symbol_link: string | null;
  f: number | null;
  offset: number | null;
  unit: string | null;
  /** 引用的 COMPU_METHOD 转换类型（LINEAR / TAB_VERB / TAB_INTP / IDENTICAL），无转换为 null。
   *  软件不支持的类型（FORM 等）给出类型关键字，这类变量的转换只能看不能改 */
  compu_type: string | null;
  /** 文字表/插值表项数，仅 TAB_* 类型有值 */
  compu_pair_count: number | null;
  /** 当前生效的字节序：变量块里显式写的优先，其次 A2L 模块级默认，都没有按小端 */
  byte_order: Endianness;
  /** 字节序是否显式写在变量块里；false 表示跟着 A2L 的默认 */
  byte_order_explicit: boolean;
}

export interface LoadOkResult {
  meta: PackageMeta;
  entry_count: number;
  /** A2L 已加载且声明的默认字节序与这个 ELF 不一致时的提示 */
  byte_order_mismatch: string | null;
}

export interface LoadStaleResult {
  /** 过期原因文案（版本不符 / ELF 已修改 / 旧 schema） */
  reason: string;
  /**
   * 重新生成该用的 ELF：打开的是 ELF 时就是它（不管文件还在不在），
   * 打开的是数据包时是包里记录的路径（旧包没记路径时按包文件名推断，可能推断失败为 null）
   */
  elf_path: string | null;
  /** ELF 文件当前是否存在 */
  elf_exists: boolean;
}

export type LoadResult =
  | ({ status: 'ok' } & LoadOkResult)
  | ({ status: 'stale' } & LoadStaleResult);

export interface PackageMeta {
  file_name: string;
  elf_path: string | null;
  entry_count: number;
  created_at: number;
}

export interface A2lLoadResult {
  path: string;
  variable_count: number;
  existing_names: string[];
  /** ELF 已加载且 A2L 声明的默认字节序与它不一致时的提示 */
  byte_order_mismatch: string | null;
}

/** 启动参数 --package / --a2l（或环境变量 A2L_TEST_PACKAGE / A2L_TEST_A2L）指定的文件，启动后只给一次 */
export interface AutoLoadFiles {
  package: string | null;
  a2l: string | null;
}

export interface GenerateResult {
  meta: PackageMeta;
  /** A2L 已加载且声明的默认字节序与这个 ELF 不一致时的提示 */
  byte_order_mismatch: string | null;
}

export interface ExportResult {
  added: number;
  skipped: number;
  existing: number;
}

export type ExportMode = 'measurement' | 'characteristic';
export type ThemeName = 'dark' | 'light' | 'midnight' | 'ocean';

export type EditActionType = 'modify' | 'delete' | 'add';

export interface A2lVariableEdit {
  action: EditActionType;
  originalName: string;
  name?: string;
  address?: string;
  data_type?: string;
  var_type?: 'MEASUREMENT' | 'CHARACTERISTIC';
  bit_mask?: string;
  /** 设成哪种字节序：只在变量块里写入 BYTE_ORDER，别的属性不动 */
  byte_order?: Endianness;
  compu_method?: string;
  f?: number;
  offset?: number;
  unit?: string;
  symbol_link?: string;
  entry?: A2lEntry;
  exportMode?: ExportMode;
}

export interface SaveResult {
  /** 真正改到的变量数。文件里没有这个名字、或者块里没有写规则 / 类型的地方，不算 */
  modified: number;
  /** 真正删掉的变量数 */
  deleted: number;
  added: number;
  /** 没处理成的条数：修改时没找到或没地方写、删除时没找到、新增时重名 */
  skipped: number;
}

export interface UpdateAddressResult {
  updated: number;
  skipped: number;
}

export interface ExcelImportRow {
  名称: string;
  link: string;
  变量类型: '观测' | '标定';
  转换关系?: string;
}

export interface ExcelImportResult {
  imported: number;
  skipped: number;
  notFound: string[];
}

export type CompuMethodType = 'LINEAR' | 'TAB_VERB' | 'TAB_INTP' | 'IDENTICAL';

export interface TabVerbPair {
  in_val: number;
  verbal: string;
}

export interface TabIntpPair {
  in_val: number;
  out_val: number;
}

export interface CompuMethodDetail {
  name: string;
  conversion_type: CompuMethodType;
  unit: string;
  description: string;
  f: number;
  offset: number;
  verb_pairs: TabVerbPair[];
  default_value: string;
  intp_pairs: TabIntpPair[];
}

export interface CompuMethodSummary {
  name: string;
  conversion_type: CompuMethodType;
  summary: string;
  unit: string;
  /** 仅线性规则有值 */
  f: number | null;
  offset: number | null;
  ref_count: number;
}

export interface CompuMethodInput {
  name: string;
  conversion_type: CompuMethodType;
  unit: string;
  description: string;
  f: number;
  offset: number;
  verb_pairs: TabVerbPair[];
  default_value: string;
  intp_pairs: TabIntpPair[];
}

export interface PreviewResult {
  raw: number;
  physical: number | null;
  verbal: string | null;
}
