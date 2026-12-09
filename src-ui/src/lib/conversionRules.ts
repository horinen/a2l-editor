import { writable, derived, get } from 'svelte/store';
import { listCompuMethods, saveA2lChanges, saveCompuMethodCmd } from './commands';
import { ensureVariableDetails, reloadA2lList } from './a2lList';
import { a2lPath, statusMessage } from './stores';
import type { A2lVariableEdit, CompuMethodInput, CompuMethodSummary } from './types';

/** 下拉框里展示的一条线性规则 */
export interface LinearRule {
  name: string;
  f: number;
  offset: number;
  unit: string;
  /** 引用这条规则的变量数 */
  refCount: number;
}

/** 转换设置的三个去向：选已有规则 / 新建规则 / 手动填系数 */
export type ConversionMode = 'rule' | 'new' | 'coefficients';

/** 界面上的转换设置 */
export interface ConversionForm {
  mode: ConversionMode;
  ruleName: string;
  newName: string;
  f: string;
  offset: string;
  unit: string;
}

/** 要写到变量上的转换目标 */
export type ConversionTarget =
  | { kind: 'rule'; name: string }
  | { kind: 'new'; name: string; f: number; offset: number; unit: string }
  | { kind: 'coefficients'; f: number; offset: number; unit: string }
  | { kind: 'off' };

export const compuMethods = writable<CompuMethodSummary[]>([]);
export const rulesLoading = writable(false);

/**
 * 这类变量的转换只能看不能改：文字表、插值表，以及软件不支持的类型（FORM 等）。
 * 线性和"无转换"（IDENTICAL）可以直接设置
 */
export function isProtectedConversion(compuType: string | null): boolean {
  return compuType !== null && compuType !== 'LINEAR' && compuType !== 'IDENTICAL';
}

/** 提示文字里对转换类型的叫法 */
export function conversionTypeLabel(compuType: string): string {
  switch (compuType) {
    case 'TAB_VERB':
      return '文字表';
    case 'TAB_INTP':
      return '插值表';
    case 'UNKNOWN':
      return '未知类型';
    default:
      return `${compuType} 类型`;
  }
}

/** 本工具自动生成的规则名前缀，排在下拉框最后 */
const AUTO_NAME_PREFIX = 'CM_F';

/** 规则名长度上限；各工具对 A2L 标识符的限制不一，取保守值 */
const MAX_NAME_LENGTH = 64;

const NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;

function toLinearRule(m: CompuMethodSummary): LinearRule {
  return {
    name: m.name,
    f: m.f ?? NaN,
    offset: m.offset ?? NaN,
    unit: m.unit,
    refCount: m.ref_count,
  };
}

/** 当前 A2L 里的线性规则；自动命名的排在最后 */
export const linearRules = derived(compuMethods, ($methods) =>
  $methods
    .filter((m) => m.conversion_type === 'LINEAR')
    .map(toLinearRule)
    .sort((a, b) => {
      const autoA = a.name.startsWith(AUTO_NAME_PREFIX) ? 1 : 0;
      const autoB = b.name.startsWith(AUTO_NAME_PREFIX) ? 1 : 0;
      return autoA - autoB || a.name.localeCompare(b.name);
    })
);

export function formatRuleCoeffs(rule: LinearRule): string {
  const coeffs =
    Number.isFinite(rule.f) && Number.isFinite(rule.offset)
      ? `${rule.f}, ${rule.offset}`
      : '—';
  return rule.unit ? `${coeffs} ${rule.unit}` : coeffs;
}

/** 解析 F / OFFSET 输入；有问题时返回提示文字 */
export function parseCoeffs(f: string, offset: string): { f: number; offset: number } | string {
  const fText = f.trim();
  const offsetText = offset.trim();
  const fVal = Number(fText);
  const offsetVal = Number(offsetText);
  if (fText === '' || offsetText === '' || !Number.isFinite(fVal) || !Number.isFinite(offsetVal)) {
    return 'F 和 OFFSET 必须填写有效数字';
  }
  return { f: fVal, offset: offsetVal };
}

/** 校验新规则名；有问题时返回提示文字 */
export function validateRuleName(name: string): string | null {
  const trimmed = name.trim();
  if (!trimmed) return '请输入规则名';
  if (trimmed.length > MAX_NAME_LENGTH) return `规则名最多 ${MAX_NAME_LENGTH} 个字符`;
  if (!NAME_RE.test(trimmed)) return '规则名只能用英文字母、数字、下划线，且不能以数字开头';
  if (trimmed.toUpperCase() === 'NO_COMPU_METHOD') return 'NO_COMPU_METHOD 是保留名，不能用';
  const taken = get(compuMethods).find((m) => m.name.toLowerCase() === trimmed.toLowerCase());
  return taken ? `已有同名规则：${taken.name}` : null;
}

/** 校验转换设置；有问题时返回提示文字 */
export function validateConversion(
  form: ConversionForm,
  ruleExists: (name: string) => boolean
): string | null {
  if (form.mode === 'rule') {
    return form.ruleName && ruleExists(form.ruleName) ? null : '请选择规则';
  }
  if (form.mode === 'new') {
    const nameError = validateRuleName(form.newName);
    if (nameError) return nameError;
  }
  const parsed = parseCoeffs(form.f, form.offset);
  return typeof parsed === 'string' ? parsed : null;
}

/** 把通过校验的转换设置变成目标 */
export function targetFromForm(form: ConversionForm): ConversionTarget {
  if (form.mode === 'rule') return { kind: 'rule', name: form.ruleName };
  const parsed = parseCoeffs(form.f, form.offset);
  if (typeof parsed === 'string') throw new Error(parsed);
  const unit = form.unit.trim();
  return form.mode === 'new'
    ? { kind: 'new', name: form.newName.trim(), ...parsed, unit }
    : { kind: 'coefficients', ...parsed, unit };
}

let refreshSeq = 0;

/** 重新加载当前 A2L 的规则列表；同时发出多次时以后发的为准 */
export async function refreshRules(): Promise<void> {
  if (!get(a2lPath)) {
    compuMethods.set([]);
    return;
  }
  const seq = ++refreshSeq;
  rulesLoading.set(true);
  try {
    const list = await listCompuMethods();
    if (seq === refreshSeq) compuMethods.set(list);
  } catch (e) {
    statusMessage.set(`❌ 加载转换规则失败: ${e}`);
  } finally {
    if (seq === refreshSeq) rulesLoading.set(false);
  }
}

/** 转换或变量变动后把规则和变量一起刷新，界面才能按一致的数据重新还原 */
export async function refreshConversionData(): Promise<void> {
  const seq = ++refreshSeq;
  rulesLoading.set(true);
  try {
    const [list] = await Promise.all([listCompuMethods(), reloadA2lList()]);
    if (seq !== refreshSeq) return;
    compuMethods.set(list);
  } catch (e) {
    statusMessage.set(`❌ 已保存，但刷新失败: ${e}`);
  } finally {
    if (seq === refreshSeq) rulesLoading.set(false);
  }
}

function linearInput(name: string, f: number, offset: number, unit: string): CompuMethodInput {
  return {
    name,
    conversion_type: 'LINEAR',
    unit,
    description: '',
    f,
    offset,
    verb_pairs: [],
    default_value: '',
    intp_pairs: [],
  };
}

/** 新建规则的目标要先把规则写进文件 */
export async function prepareTarget(target: ConversionTarget): Promise<void> {
  if (target.kind === 'new') {
    await saveCompuMethodCmd(linearInput(target.name, target.f, target.offset, target.unit));
  }
}

/** 把转换目标写进一条变量改动；新建规则的目标须先调用 prepareTarget */
export function fillChange(change: A2lVariableEdit, target: ConversionTarget): void {
  switch (target.kind) {
    case 'new':
    case 'rule':
      change.compu_method = target.name;
      break;
    case 'off':
      change.compu_method = 'NO_COMPU_METHOD';
      break;
    case 'coefficients':
      change.f = target.f;
      change.offset = target.offset;
      change.unit = target.unit;
      break;
  }
}

export interface ApplyResult {
  /** 真正改到的变量数，以后端返回的为准 */
  applied: number;
  /** 转换只能看不能改（文字表、不支持的类型）而被跳过的变量数 */
  skipped: number;
  /** 发给了后端但没改到的变量数：文件里已经没有这个名字，或者它的块里没有写规则的地方 */
  notChanged: number;
}

/**
 * 给一批变量设置转换，一次写完。
 * skipProtected：批量时跳过转换只能看不能改的变量（文字表、不支持的类型），不动它们
 */
export async function applyConversion(
  names: string[],
  target: ConversionTarget,
  options: { skipProtected: boolean }
): Promise<ApplyResult> {
  await prepareTarget(target);

  const byName = await ensureVariableDetails(names);
  const edits: A2lVariableEdit[] = [];
  let skipped = 0;
  for (const name of names) {
    const v = byName.get(name);
    if (!v) continue;
    if (options.skipProtected && isProtectedConversion(v.compu_type)) {
      skipped++;
      continue;
    }
    const change: A2lVariableEdit = { action: 'modify', originalName: name };
    fillChange(change, target);
    edits.push(change);
  }

  // 改到的数量取后端返回的 modified，不用发出去的条数：没改到的由后端记在 skipped 里
  const result = edits.length > 0 ? await saveA2lChanges(edits) : undefined;
  await refreshConversionData();
  return { applied: result?.modified ?? 0, skipped, notChanged: result?.skipped ?? 0 };
}

/** 修改一条已有线性规则的系数；引用它的变量自动跟着变 */
export async function updateLinearRule(
  name: string,
  f: number,
  offset: number,
  unit: string
): Promise<void> {
  await saveCompuMethodCmd(linearInput(name, f, offset, unit));
  await refreshConversionData();
}
