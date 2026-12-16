import { get, writable } from 'svelte/store';
import {
  a2lVariables, a2lTotalCount, a2lMatchCount, a2lNames, a2lSearchQuery, a2lSelectedNames,
  a2lSortConfigs, a2lSortMode
} from './stores';
import {
  A2L_LIST_WINDOW, getA2lNames, getA2lVariables, searchA2lCount, searchA2lVariables
} from './commands';
import type { A2lVariable } from './types';

/**
 * A2L 列表的数据来源。
 *
 * 搜索和排序都在后端做，列表里只放排在前面的一窗结果（A2L_LIST_WINDOW 条），
 * 文件再大界面也只拿这一窗。所以 a2lVariables 不是文件里的全部变量：
 * 按名字查变量（编辑区、批量设置、复制地址、Excel 导入）一律走 ensureVariableDetails。
 */

// 同时发出多次搜索时以后发的为准，先发后到的结果直接丢掉
let searchSeq = 0;
// 文件变动后的刷新同理
let refreshSeq = 0;

/** 按搜索词和排序设置向后端取一窗结果，以及匹配到的总数 */
function fetchWindow(query: string): Promise<{ rows: A2lVariable[]; count: number }> {
  return Promise.all([
    searchA2lVariables(
      query, 0, A2L_LIST_WINDOW, get(a2lSortConfigs), get(a2lSortMode) === 'natural'
    ),
    searchA2lCount(query),
  ]).then(([rows, count]) => ({ rows, count }));
}

/** 换搜索词、换排序时调用：重新取一窗。文件没变，变量详情不用动 */
export async function runA2lSearch(query: string): Promise<void> {
  const seq = ++searchSeq;
  const { rows, count } = await fetchWindow(query);
  if (seq !== searchSeq) return;
  a2lVariables.set(rows);
  a2lMatchCount.set(count);
  seedDetails(rows);
}

/**
 * 文件变动后调用（打开、保存、删除、导出、导入、更新地址）：重新取当前这一窗，
 * 并把变量详情整体换成最新的。数据到了才替换，替换之前编辑区继续显示原来的内容。
 * 文件里现有的变量名（a2lNames）也一起换成最新的：增、删、改名之后，添加对话框的
 * 重名校验和 ELF 列表的置灰标记都靠它
 */
export async function reloadA2lList(): Promise<void> {
  const query = get(a2lSearchQuery);
  const selected = Array.from(get(a2lSelectedNames));
  const refresh = ++refreshSeq;
  const search = ++searchSeq;
  const [{ rows, count }, total, selectedRows, names] = await Promise.all([
    fetchWindow(query),
    searchA2lCount(''),
    getA2lVariables(selected),
    getA2lNames(),
  ]);
  // 后面又有一次刷新时，数据以那一次为准
  if (refresh !== refreshSeq) return;
  // 期间换了搜索词的话，列表留给那次搜索去更新
  if (search === searchSeq) {
    a2lVariables.set(rows);
    a2lMatchCount.set(count);
  }
  a2lTotalCount.set(total);
  a2lNames.set(new Set(names));
  replaceDetails([rows, selectedRows]);
}

// 变量详情，按名字存。列表里显示过的直接留用，这样在列表里点一行，编辑区马上有数据；
// 没显示过的（比如选了变量之后换了搜索词）按名字向后端要。
// 搜索不会替换已有的条目：编辑区里没保存的输入不该因为换搜索词被重置
let details = new Map<string, A2lVariable>();
// 这次详情里向后端问过、文件里确实没有的名字；详情整体换掉时清空
let missingNames = new Set<string>();
// 详情整体换掉的次数。按名字查询在等待期间如果赶上了替换，查回来的可能已经过期，要重查
let detailsEpoch = 0;
/** 详情有增减或整体替换时变化，编辑区靠它重新读取 */
export const a2lDetailsVersion = writable(0);

/** 把取回来的一窗记进详情；已有的条目保留（见上） */
function seedDetails(rows: A2lVariable[]): void {
  for (const v of rows) {
    if (!details.has(v.name)) details.set(v.name, v);
  }
}

/** 整体换详情：只保留这次取回来的 */
function replaceDetails(rowLists: A2lVariable[][]): void {
  const fresh = new Map<string, A2lVariable>();
  for (const rows of rowLists) {
    for (const v of rows) {
      if (!fresh.has(v.name)) fresh.set(v.name, v);
    }
  }
  details = fresh;
  missingNames = new Set();
  detailsEpoch++;
  a2lDetailsVersion.update(n => n + 1);
}

export function getVariableDetail(name: string): A2lVariable | undefined {
  return details.get(name);
}

/**
 * 按名字取变量详情：已有的直接给，缺的一次向后端要。
 * 返回的 Map 里没有的名字，是文件里确实不存在的
 */
export async function ensureVariableDetails(names: string[]): Promise<Map<string, A2lVariable>> {
  const wanted = Array.from(new Set(names));
  for (;;) {
    const epoch = detailsEpoch;
    const absent = wanted.filter(n => !details.has(n) && !missingNames.has(n));
    if (absent.length === 0) break;

    const rows = await getA2lVariables(absent);
    // 等待期间详情被整体换过：换之前查到的可能已经过期，按新的详情重查
    if (epoch !== detailsEpoch) continue;

    seedDetails(rows);
    for (const n of absent) {
      if (!details.has(n)) missingNames.add(n);
    }
    a2lDetailsVersion.update(n => n + 1);
    break;
  }

  const byName = new Map<string, A2lVariable>();
  for (const n of wanted) {
    const v = details.get(n);
    if (v) byName.set(n, v);
  }
  return byName;
}
