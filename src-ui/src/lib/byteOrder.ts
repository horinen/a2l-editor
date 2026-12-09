import { saveA2lChanges } from './commands';
import { ensureVariableDetails, reloadA2lList } from './a2lList';
import type { A2lVariableEdit, Endianness } from './types';

/** 界面文字里对字节序的叫法 */
export function byteOrderLabel(byteOrder: Endianness): string {
  return byteOrder === 'big' ? '大端' : '小端';
}

/** 把字节序不一致的提示接在状态栏文字后面；没有提示时原样返回 */
export function withByteOrderHint(message: string, hint: string | null): string {
  return hint ? `${message}；⚠️ ${hint}` : message;
}

export interface ApplyByteOrderResult {
  /** 真正改到的变量数，以后端返回的为准 */
  applied: number;
  /** 本来就是这个字节序的变量数 */
  skipped: number;
  /** 发给了后端但没改到的变量数：文件里已经没有这个名字，或者它的块里改不了 */
  notChanged: number;
}

/**
 * 给一批变量设置字节序，一次写完。只写 BYTE_ORDER，BIT_MASK 等其他属性不动。
 * 已经是这个字节序的变量跳过，包括靠 A2L 默认得到的
 */
export async function applyByteOrder(
  names: string[],
  byteOrder: Endianness
): Promise<ApplyByteOrderResult> {
  const byName = await ensureVariableDetails(names);
  const edits: A2lVariableEdit[] = [];
  let skipped = 0;
  for (const name of names) {
    const v = byName.get(name);
    if (!v) continue;
    if (v.byte_order === byteOrder) {
      skipped++;
      continue;
    }
    edits.push({ action: 'modify', originalName: name, byte_order: byteOrder });
  }

  // 改到的数量取后端返回的 modified，不用发出去的条数
  const result = edits.length > 0 ? await saveA2lChanges(edits) : undefined;
  await reloadA2lList();
  return { applied: result?.modified ?? 0, skipped, notChanged: result?.skipped ?? 0 };
}
