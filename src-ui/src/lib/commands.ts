import { invoke } from '@tauri-apps/api/core';
import type { 
  A2lEntry, 
  A2lVariable, 
  A2lVariableEdit,
  LoadResult, 
  A2lLoadResult, 
  ExportResult,
  SaveResult,
  UpdateAddressResult,
  ExportMode,
  CompuMethodSummary,
  CompuMethodDetail,
  CompuMethodInput,
  PreviewResult,
  GenerateResult,
  AutoLoadFiles,
} from './types';
import type { SortConfig } from './stores';

// 文件操作
export async function loadElf(path: string): Promise<LoadResult> {
  return invoke('load_elf', { path });
}

export async function loadPackage(path: string): Promise<LoadResult> {
  return invoke('load_package', { path });
}

export async function generatePackage(elfPath: string, outputPath?: string): Promise<GenerateResult> {
  return invoke('generate_package', { elfPath, outputPath });
}

export async function loadA2l(path: string): Promise<A2lLoadResult> {
  return invoke('load_a2l', { path });
}

/** 启动参数（或环境变量）指定的文件，只在启动后给一次；取过之后再调返回的都是 null */
export async function takeAutoLoadFiles(): Promise<AutoLoadFiles> {
  return invoke('take_auto_load_files');
}

/** A2L 列表一次取回的行数。匹配结果更多时列表只显示这一窗并给出提示，搜索仍然覆盖全部变量 */
export const A2L_LIST_WINDOW = 10000;

// 变量查询
export async function searchElfEntries(
  query: string, 
  offset = 0, 
  limit = 10000,
  sortField: 'name' | 'address' = 'name',
  sortOrder: 'asc' | 'desc' = 'asc',
  naturalSort = false
): Promise<A2lEntry[]> {
  return invoke('search_elf_entries', { 
    query, 
    offset, 
    limit,
    sortField,
    sortOrder,
    naturalSort
  });
}

export async function getElfCount(): Promise<number> {
  return invoke('get_elf_count');
}

export async function searchElfCount(query: string): Promise<number> {
  return invoke('search_elf_count', { query });
}

/**
 * 搜索 A2L 变量，返回从 offset 起最多 limit 条；传了排序键时先排好序，不传按文件顺序。
 * 结果会被 limit 截断，界面取列表走 a2lList.ts，不要拿它当"文件里的全部变量"
 */
export async function searchA2lVariables(
  query: string,
  offset: number,
  limit: number,
  sort?: SortConfig[],
  naturalSort = false
): Promise<A2lVariable[]> {
  return invoke('search_a2l_variables', { query, offset, limit, sort, naturalSort });
}

/** 当前搜索词匹配到的变量数，不受列表显示条数的限制 */
export async function searchA2lCount(query: string): Promise<number> {
  return invoke('search_a2l_count', { query });
}

/** 文件里现有的全部变量名；界面靠它判断一个名字在不在 A2L 里 */
export async function getA2lNames(): Promise<string[]> {
  return invoke('get_a2l_names');
}

/** 按名字取变量详情；文件里没有的名字不出现在结果里 */
export async function getA2lVariables(names: string[]): Promise<A2lVariable[]> {
  return invoke('get_a2l_variables', { names });
}

// 导出/删除
export async function exportEntries(indices: number[], mode: ExportMode): Promise<ExportResult> {
  return invoke('export_entries', { indices, mode });
}

export async function deleteVariables(names: string[]): Promise<number> {
  return invoke('delete_variables', { names });
}

export async function saveA2lChanges(edits: A2lVariableEdit[]): Promise<SaveResult> {
  const inputEdits = edits.map(e => ({
    action: e.action,
    original_name: e.originalName,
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
    entry: e.entry,
    export_mode: e.exportMode,
  }));
  return invoke('save_a2l_changes', { edits: inputEdits });
}

export async function updateA2lAddresses(): Promise<UpdateAddressResult> {
  return invoke('update_a2l_addresses');
}

// COMPU_METHOD 管理
export async function listCompuMethods(): Promise<CompuMethodSummary[]> {
  return invoke('list_compu_methods');
}

export async function getCompuMethod(name: string): Promise<CompuMethodDetail> {
  return invoke('get_compu_method', { name });
}

export async function saveCompuMethodCmd(method: CompuMethodInput): Promise<void> {
  return invoke('save_compu_method_cmd', { method });
}

export async function deleteCompuMethodCmd(name: string): Promise<number> {
  return invoke('delete_compu_method_cmd', { name });
}

export async function previewCompuMethodCmd(
  method: CompuMethodInput,
  rawValues: number[]
): Promise<PreviewResult[]> {
  return invoke('preview_compu_method_cmd', { method, rawValues });
}
