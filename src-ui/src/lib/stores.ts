import { writable, derived, get } from 'svelte/store';
import type { A2lEntry, A2lVariable, ThemeName } from './types';

// 排序类型定义
export type SortField = 'name' | 'address';
export type SortOrder = 'asc' | 'desc';
export interface SortConfig {
  field: SortField;
  order: SortOrder;
}

export type SortMode = 'lexicographic' | 'natural';

// ELF 变量 (右侧面板)
export const elfEntries = writable<A2lEntry[]>([]);
export const elfFilteredCount = writable<number>(0);
export const elfTotalCount = writable<number>(0);
export const elfSearchQuery = writable<string>('');
export const elfSelectedIndices = writable<Set<number>>(new Set());
export const lastElfSelectedDisplayPos = writable<number | null>(null);
export const elfSortConfigs = writable<SortConfig[]>([{ field: 'name', order: 'asc' }]);
export const elfSortMode = writable<SortMode>('lexicographic');

// A2L 变量 (左侧面板)
// a2lVariables 只是列表当前显示的一窗（后端搜索、排序后的前若干条），不是文件里的全部变量；
// 按名字查变量走 a2lList.ts 的 ensureVariableDetails
export const a2lVariables = writable<A2lVariable[]>([]);
/** 当前 A2L 里的变量总数：面板标题和文件信息显示的数字 */
export const a2lTotalCount = writable<number>(0);
/** 当前搜索词匹配到的变量数，可能比列表显示的多 */
export const a2lMatchCount = writable<number>(0);
export const a2lSearchQuery = writable<string>('');
export const a2lSelectedNames = writable<Set<string>>(new Set());
export const lastA2lSelectedName = writable<string | null>(null);
export const a2lSortConfigs = writable<SortConfig[]>([{ field: 'name', order: 'asc' }]);
export const a2lSortMode = writable<SortMode>('lexicographic');

// 文件状态
export const elfPath = writable<string | null>(null);
export const elfFileName = writable<string | null>(null);
export const elfFileSize = writable<string | null>(null);
export const packagePath = writable<string | null>(null);
export const a2lPath = writable<string | null>(null);
// 文件里现有的全部变量名。打开 A2L 时设一次，之后由 reloadA2lList() 每次刷新列表时换成最新的
export const a2lNames = writable<Set<string>>(new Set());

// 应用状态
export const statusMessage = writable<string>('💡 文件 → 打开 ELF 开始使用');
export const isLoading = writable<boolean>(false);
export const loadProgress = writable<number>(0);

// 对话框状态
export const showExportDialog = writable<boolean>(false);
export const showGenerateDialog = writable<boolean>(false);
// 生成对话框顶部的原因提示（缓存过期时展示，如"数据包由解析器版本 X 生成…"）
export const generateDialogNotice = writable<string | null>(null);
export const showAboutDialog = writable<boolean>(false);
export const showHelpDialog = writable<boolean>(false);
export const showCompuMethodPanel = writable<boolean>(false);
export const exportMode = writable<'measurement' | 'characteristic'>('measurement');
export const exportPreview = writable<{ added: number; skipped: number; existing: number } | null>(null);

// 主题
export const currentTheme = writable<ThemeName>('dark');

// 派生状态
export const elfSelectedCount = derived(elfSelectedIndices, $set => $set.size);
export const a2lSelectedCount = derived(a2lSelectedNames, $set => $set.size);

// 清除 ELF 选择
export function clearElfSelection() {
  elfSelectedIndices.set(new Set());
}

// 清除 A2L 选择
export function clearA2lSelection() {
  a2lSelectedNames.set(new Set());
}

// 切换 ELF 选中
// displayIndex: 当前点击项在显示列表中的位置（0, 1, 2, ...）
// entryIndex: 当前点击项的原始索引（entry.index）
// displayIndices: 显示列表中所有项的原始索引数组
export function toggleElfSelection(
  displayIndex: number, 
  entryIndex: number, 
  ctrlKey: boolean, 
  shiftKey: boolean, 
  displayIndices: number[]
) {
  elfSelectedIndices.update(set => {
    const newSet = new Set(set);
    
    if (shiftKey && displayIndices.length > 0) {
      const lastPos = get(lastElfSelectedDisplayPos);
      if (lastPos !== null) {
        const start = Math.min(lastPos, displayIndex);
        const end = Math.max(lastPos, displayIndex);
        for (let i = start; i <= end; i++) {
          newSet.add(displayIndices[i]);
        }
        return newSet;
      }
    }
    
    if (ctrlKey) {
      if (newSet.has(entryIndex)) {
        newSet.delete(entryIndex);
      } else {
        newSet.add(entryIndex);
      }
      lastElfSelectedDisplayPos.set(displayIndex);
    } else {
      newSet.clear();
      newSet.add(entryIndex);
      lastElfSelectedDisplayPos.set(displayIndex);
    }
    return newSet;
  });
}

// 切换 A2L 选中
// name: 当前点击项的变量名
// allNames: 显示列表中所有项的名称数组（用于 Shift 多选）
export function toggleA2lSelection(
  name: string, 
  ctrlKey: boolean, 
  shiftKey: boolean, 
  allNames: string[]
) {
  a2lSelectedNames.update(set => {
    const newSet = new Set(set);
    
    if (shiftKey && allNames.length > 0) {
      const lastName = get(lastA2lSelectedName);
      if (lastName !== null) {
        const startIdx = allNames.indexOf(lastName);
        const endIdx = allNames.indexOf(name);
        if (startIdx !== -1 && endIdx !== -1) {
          const start = Math.min(startIdx, endIdx);
          const end = Math.max(startIdx, endIdx);
          for (let i = start; i <= end; i++) {
            newSet.add(allNames[i]);
          }
          return newSet;
        }
      }
    }
    
    if (ctrlKey) {
      if (newSet.has(name)) {
        newSet.delete(name);
      } else {
        newSet.add(name);
      }
      lastA2lSelectedName.set(name);
    } else {
      newSet.clear();
      newSet.add(name);
      lastA2lSelectedName.set(name);
    }
    return newSet;
  });
}

// 全选 ELF
export function selectAllElf() {
  elfEntries.update(entries => {
    const indices = new Set(entries.map((_, i) => i));
    elfSelectedIndices.set(indices);
    return entries;
  });
}

// 全选 A2L
export function selectAllA2l() {
  a2lVariables.update(vars => {
    const names = new Set(vars.map(v => v.name));
    a2lSelectedNames.set(names);
    return vars;
  });
}

// 排序工具函数
export function toggleSort(configs: SortConfig[], field: SortField, shiftKey: boolean): SortConfig[] {
  const existingIndex = configs.findIndex(c => c.field === field);
  
  if (existingIndex === -1) {
    // 新字段
    if (shiftKey) {
      return [...configs, { field, order: 'asc' }];
    } else {
      return [{ field, order: 'asc' }];
    }
  }
  
  const existing = configs[existingIndex];
  if (existing.order === 'asc') {
    // 升序变降序
    const newConfigs = [...configs];
    newConfigs[existingIndex] = { field, order: 'desc' };
    return newConfigs;
  } else {
    // 降序则移除该排序
    const newConfigs = configs.filter(c => c.field !== field);
    return newConfigs.length > 0 ? newConfigs : [{ field: 'name', order: 'asc' }];
  }
}
