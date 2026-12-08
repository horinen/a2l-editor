import { get } from 'svelte/store';
import { saveA2lChanges, searchA2lVariables } from './commands';
import { a2lVariables } from './stores';
import type { A2lVariable, A2lVariableEdit, Endianness } from './types';

/** 界面文字里对字节序的叫法 */
export function byteOrderLabel(byteOrder: Endianness): string {
  return byteOrder === 'big' ? '大端' : '小端';
}

/** 把字节序不一致的提示接在状态栏文字后面；没有提示时原样返回 */
export function withByteOrderHint(message: string, hint: string | null): string {
  return hint ? `${message}；⚠️ ${hint}` : message;
}

export interface ApplyByteOrderResult {
  applied: number;
  skipped: number;
}

/**
 * 给一批变量设置字节序，一次写完。只写 BYTE_ORDER，BIT_MASK 等其他属性不动。
 * 已经是这个字节序的变量跳过，包括靠 A2L 默认得到的
 */
export async function applyByteOrder(
  names: string[],
  byteOrder: Endianness
): Promise<ApplyByteOrderResult> {
  const byName = new Map<string, A2lVariable>(get(a2lVariables).map((v) => [v.name, v]));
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

  if (edits.length > 0) await saveA2lChanges(edits);
  a2lVariables.set(await searchA2lVariables('', 0, 10000));
  return { applied: edits.length, skipped };
}
