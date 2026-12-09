<script lang="ts">
  import {
    a2lSelectedNames, a2lPath, statusMessage
  } from '$lib/stores';
  import { saveA2lChanges } from '$lib/commands';
  import { a2lDetailsVersion, ensureVariableDetails, getVariableDetail } from '$lib/a2lList';
  import {
    linearRules, rulesLoading, formatRuleCoeffs, parseCoeffs, validateRuleName,
    validateConversion, targetFromForm, prepareTarget, fillChange, applyConversion,
    refreshRules, refreshConversionData, isProtectedConversion, conversionTypeLabel
  } from '$lib/conversionRules';
  import type { ConversionTarget } from '$lib/conversionRules';
  import { applyByteOrder, byteOrderLabel } from '$lib/byteOrder';
  import type { A2lVariable, A2lVariableEdit, Endianness } from '$lib/types';
  import EditRuleDialog from './EditRuleDialog.svelte';

  const A2L_TYPES = ['UBYTE', 'SBYTE', 'UWORD', 'SWORD', 'ULONG', 'SLONG', 'A_UINT64', 'A_INT64', 'FLOAT32_IEEE', 'FLOAT64_IEEE'];

  function getDefaultBitMask(dataType: string): string {
    const masks: Record<string, string> = {
      'UBYTE': '0x00',
      'SBYTE': '0x00',
      'UWORD': '0x0000',
      'SWORD': '0x0000',
      'ULONG': '0x00000000',
      'SLONG': '0x00000000',
      'A_UINT64': '0x0000000000000000',
      'A_INT64': '0x0000000000000000',
      'FLOAT32_IEEE': '0x00000000',
      'FLOAT64_IEEE': '0x0000000000000000',
    };
    return masks[dataType] || '0x00';
  }

  /** 当前变量的线性转换状态快照；nonLinear 是只能看不能改的转换类型关键字（文字表/插值表/不支持的类型） */
  interface ConversionState {
    on: boolean;
    ruleName: string | null;
    f: string;
    offset: string;
    unit: string;
    nonLinear: string | null;
    pairCount: number | null;
    /** 保存前的转换设置签名，用来判断有没有改动 */
    signature: string;
  }

  /** 规则下拉框里除规则名以外的两个选项 */
  const MANUAL_OPTION = '__manual__';
  const NEW_OPTION = '__new__';

  let editBuffer = $state<{
    name: string;
    address: string;
    data_type: string;
    byte_order: Endianness;
    bit_mask: string;
  }>({ name: '', address: '', data_type: '', byte_order: 'little', bit_mask: '' });

  let originalValues = $state<{
    name: string;
    address: string;
    data_type: string;
    byte_order: Endianness;
    bit_mask: string;
  } | null>(null);

  /** 当前变量块里是否显式写了 BYTE_ORDER；没写时生效值来自 A2L 的默认 */
  let originalByteOrderExplicit = $state(true);

  let originalConversion = $state<ConversionState | null>(null);

  // 转换设置：单个和批量共用同一套控件
  let conversionOn = $state(false);
  let batchMode = $state<'linear' | 'off'>('linear');
  let mode = $state<'rule' | 'new' | 'coefficients'>('rule');
  let ruleName = $state('');
  let newName = $state('');
  let f = $state('');
  let offset = $state('');
  let unit = $state('');
  let selectVal = $state('');

  let editingRule = $state<string | null>(null);

  /** 正在进行哪种保存：转换设置还是字节序。两者共用，避免同时写文件 */
  let savingKind = $state<'conversion' | 'byteOrder' | ''>('');
  let isSaving = $derived(savingKind !== '');

  // 批量改字节序：和转换设置分开保存，互不影响
  let batchByteOrder = $state<Endianness | ''>('');

  // 选中的变量的详情按名字取。列表里显示过的已经在手上，所以点一行编辑区马上有内容
  let selectedVariables = $derived.by(() => {
    $a2lDetailsVersion;
    return Array.from($a2lSelectedNames)
      .map((name) => getVariableDetail(name))
      .filter((v): v is A2lVariable => v !== undefined);
  });

  $effect(() => {
    // 选中的变量不在列表当前这一窗里时，详情还没取回来：按名字向后端要
    const names = Array.from($a2lSelectedNames);
    ensureVariableDetails(names).catch((e) => statusMessage.set(`❌ 加载变量详情失败: ${e}`));
  });

  let single = $derived(selectedVariables.length === 1 ? (selectedVariables[0] ?? null) : null);

  $effect(() => {
    // 切换 A2L 文件时重新加载规则列表
    $a2lPath;
    void refreshRules();
  });

  $effect(() => {
    const v = single;
    if (!v) {
      originalValues = null;
      originalConversion = null;
      return;
    }

    const address = v.address || '';
    const bitMask = v.bit_mask || getDefaultBitMask(v.data_type);
    editBuffer = {
      name: v.name,
      address,
      data_type: v.data_type,
      byte_order: v.byte_order,
      bit_mask: bitMask,
    };
    originalValues = {
      name: v.name,
      address,
      data_type: v.data_type,
      byte_order: v.byte_order,
      bit_mask: bitMask,
    };
    originalByteOrderExplicit = v.byte_order_explicit;

    // 依赖规则列表：列表加载完后按最新结果重新还原
    const on = v.compu_type === 'LINEAR' && v.f != null && v.offset != null;
    const ruleKnown = on && v.compu_method != null && $linearRules.some((r) => r.name === v.compu_method);
    const fText = on && v.f != null ? String(v.f) : '';
    const offsetText = on && v.offset != null ? String(v.offset) : '';
    const unitText = on ? (v.unit || '') : '';
    originalConversion = {
      on,
      ruleName: on ? v.compu_method : null,
      f: fText,
      offset: offsetText,
      unit: unitText,
      nonLinear: isProtectedConversion(v.compu_type) ? v.compu_type : null,
      pairCount: v.compu_pair_count,
      signature: !on
        ? 'off'
        : ruleKnown
          ? `rule:${v.compu_method}`
          : `coeff:${fText}|${offsetText}|${unitText}`,
    };

    conversionOn = on;
    resetPicker();
    if (on) {
      if (ruleKnown && v.compu_method != null) {
        mode = 'rule';
        ruleName = v.compu_method;
      } else {
        // 规则不在列表里（引用未定义），退回按系数显示
        mode = 'coefficients';
        f = fText;
        offset = offsetText;
        unit = unitText;
      }
    }
  });

  $effect(() => {
    // 换了一批选中的变量时，把批量的设置恢复初始
    if ($a2lSelectedNames.size > 1) {
      batchMode = 'linear';
      resetPicker();
      batchByteOrder = '';
    }
  });

  $effect(() => {
    selectVal = mode === 'rule' ? ruleName : mode === 'coefficients' ? MANUAL_OPTION : NEW_OPTION;
  });

  let currentRule = $derived($linearRules.find((r) => r.name === ruleName) ?? null);

  let conversionError = $derived(
    validateConversion(
      { mode, ruleName, newName, f, offset, unit },
      (name) => $linearRules.some((r) => r.name === name)
    )
  );

  /** 界面上的转换设置签名，和保存前的签名比较判断有没有改动 */
  let signature = $derived.by(() => {
    if (!conversionOn) return 'off';
    if (mode === 'rule') return `rule:${ruleName}`;
    const coeffs = `${f.trim()}|${offset.trim()}|${unit.trim()}`;
    return mode === 'new' ? `new:${newName.trim()}|${coeffs}` : `coeff:${coeffs}`;
  });

  let hasFieldChanges = $derived(
    !!originalValues && (
      editBuffer.name !== originalValues.name ||
      editBuffer.address !== originalValues.address ||
      editBuffer.data_type !== originalValues.data_type ||
      editBuffer.byte_order !== originalValues.byte_order ||
      editBuffer.bit_mask !== originalValues.bit_mask
    )
  );

  let conversionChanged = $derived(originalConversion !== null && signature !== originalConversion.signature);

  let batchInfo = $derived.by(() => {
    let linear = 0;
    let readOnly = 0;
    for (const v of selectedVariables) {
      if (v.compu_type === 'LINEAR') {
        linear++;
      } else if (isProtectedConversion(v.compu_type)) {
        readOnly++;
      }
    }
    return { total: selectedVariables.length, linear, readOnly };
  });

  /** 选中的变量里，改成所选字节序后真正会变的有几个 */
  let batchByteOrderTargets = $derived(
    batchByteOrder === ''
      ? 0
      : selectedVariables.filter((v) => v.byte_order !== batchByteOrder).length
  );

  let canSave = $derived.by(() => {
    if (isSaving) return false;
    if (single) return (hasFieldChanges || conversionChanged) && (!conversionOn || conversionError === null);
    return selectedVariables.length > 1 && (batchMode === 'off' || conversionError === null);
  });

  /** 选中的规则被多个变量共用时，说明"换规则"和"改规则"的影响范围不同 */
  let sharedHint = $derived(
    conversionOn && mode === 'rule' && currentRule && currentRule.refCount > 1
      ? `${ruleName} 有 ${currentRule.refCount} 个变量在用。给当前变量换规则只影响它自己；点「✏️ 修改这条规则」会影响全部。`
      : ''
  );

  function resetPicker() {
    mode = 'rule';
    ruleName = '';
    newName = '';
    f = '';
    offset = '';
    unit = '';
  }

  function handleConversionToggle() {
    conversionOn = !conversionOn;
  }

  function handleRuleSelect() {
    if (selectVal === MANUAL_OPTION || selectVal === NEW_OPTION) {
      // 转去手填或新建时，用原来那条规则的系数做起点
      const base = currentRule && Number.isFinite(currentRule.f) ? currentRule : null;
      if (f === '' && offset === '') {
        f = base ? String(base.f) : '1';
        offset = base ? String(base.offset) : '0';
        unit = base ? base.unit : '';
      }
      mode = selectVal === MANUAL_OPTION ? 'coefficients' : 'new';
    } else {
      mode = 'rule';
      ruleName = selectVal;
    }
  }

  async function handleSave() {
    if (!originalValues || !single || !canSave || isSaving) return;

    const change: A2lVariableEdit = {
      action: 'modify',
      originalName: originalValues.name,
    };

    savingKind = 'conversion';
    statusMessage.set('⏳ 正在保存...');

    try {
      if (conversionChanged) {
        const target: ConversionTarget = conversionOn
          ? targetFromForm({ mode, ruleName, newName, f, offset, unit })
          : { kind: 'off' };
        await prepareTarget(target);
        fillChange(change, target);
      }

      if (editBuffer.name !== originalValues.name) change.name = editBuffer.name;
      if (editBuffer.address !== originalValues.address) change.address = editBuffer.address;
      if (editBuffer.data_type !== originalValues.data_type) change.data_type = editBuffer.data_type;
      if (editBuffer.byte_order !== originalValues.byte_order) change.byte_order = editBuffer.byte_order;
      if (editBuffer.bit_mask !== originalValues.bit_mask) change.bit_mask = editBuffer.bit_mask;

      const result = await saveA2lChanges([change]);
      await refreshConversionData();
      // 后端只把真正改到的计入 modified。为 0 说明文件里没有这个变量，或者它的块里没有写
      // 规则 / 类型的那一行，这时不能报「已保存」
      statusMessage.set(
        result.modified === 1
          ? '✅ 已保存'
          : `⚠️ 没有改动：文件里找不到 ${originalValues.name}，或者它的块里没有可改的内容`
      );
    } catch (e) {
      statusMessage.set(`❌ 保存失败: ${e}`);
    }

    savingKind = '';
  }

  async function handleBatchSave() {
    if (!canSave || isSaving) return;

    savingKind = 'conversion';
    statusMessage.set('⏳ 正在保存...');

    try {
      const target: ConversionTarget = batchMode === 'off'
        ? { kind: 'off' }
        : targetFromForm({ mode, ruleName, newName, f, offset, unit });
      const { applied, skipped, notChanged } = await applyConversion(
        selectedVariables.map((v) => v.name),
        target,
        { skipProtected: true }
      );
      const done = batchMode === 'off' ? `已关闭 ${applied} 个变量的转换` : `已给 ${applied} 个变量设置转换`;
      // 没改到的分两类报：转换只能看不能改的，和后端没改成的
      const untouched = [
        skipped > 0 ? `${skipped} 个文字表或不支持类型的变量未改动` : '',
        notChanged > 0 ? `${notChanged} 个在文件里找不到或改不了` : ''
      ].filter(Boolean).join('，');
      statusMessage.set(`✅ ${done}${untouched ? `（另有 ${untouched}）` : ''}`);
      // 保存成功后回到初始状态，保存按钮随之变灰，表示这一批已经处理完
      batchMode = 'linear';
      resetPicker();
    } catch (e) {
      statusMessage.set(`❌ 保存失败: ${e}`);
    }

    savingKind = '';
  }

  async function handleBatchByteOrder() {
    const target = batchByteOrder;
    if (target === '' || batchByteOrderTargets === 0 || isSaving) return;

    savingKind = 'byteOrder';
    statusMessage.set('⏳ 正在保存...');

    try {
      const { applied, skipped, notChanged } = await applyByteOrder(
        selectedVariables.map((v) => v.name),
        target
      );
      statusMessage.set(
        `✅ 已把 ${applied} 个变量设为${byteOrderLabel(target)}${skipped > 0 ? `（另有 ${skipped} 个本来就是）` : ''}${notChanged > 0 ? `，${notChanged} 个没改到` : ''}`
      );
      // 处理完这一批后回到未选择，按钮随之变灰
      batchByteOrder = '';
    } catch (e) {
      statusMessage.set(`❌ 保存失败: ${e}`);
    }

    savingKind = '';
  }
</script>

{#snippet conversionPicker()}
  {@const nameError = mode === 'new' && newName.trim() !== '' ? validateRuleName(newName) : null}
  {@const coeffError = parseCoeffs(f, offset)}
  <div class="editor-row">
    <label>
      <span class="field-label">规则</span>
      <select class="field-select" bind:value={selectVal} onchange={handleRuleSelect} disabled={isSaving}>
        <option value="">— 选择已有规则 —</option>
        {#if $rulesLoading && $linearRules.length === 0}
          <option value="" disabled>规则加载中…</option>
        {/if}
        <optgroup label="已有的规则">
          {#each $linearRules as r (r.name)}
            <option value={r.name}>{r.name}（{formatRuleCoeffs(r)}）</option>
          {/each}
        </optgroup>
        <optgroup label="其他">
          <option value={MANUAL_OPTION}>✍ 手动填系数（不起名）</option>
          <option value={NEW_OPTION}>➕ 新建规则…</option>
        </optgroup>
      </select>
    </label>
    {#if mode === 'rule' && currentRule}
      <button
        class="btn-link"
        onclick={() => (editingRule = currentRule.name)}
        disabled={isSaving}
        title="修改规则本身，所有使用它的变量都会跟着变">✏️ 修改这条规则</button>
    {/if}
  </div>
  {#if mode === 'rule' && currentRule}
    <div class="rule-readonly">
      <span>F <b>{Number.isFinite(currentRule.f) ? currentRule.f : '—'}</b></span>
      <span>OFFSET <b>{Number.isFinite(currentRule.offset) ? currentRule.offset : '—'}</b></span>
      <span>Unit <b>{currentRule.unit || '—'}</b></span>
    </div>
  {:else if mode !== 'rule'}
    {#if mode === 'new'}
      <div class="editor-row">
        <label>
          <span class="field-label">规则名</span>
          <input
            type="text"
            bind:value={newName}
            class="field-input"
            placeholder="如 Temp_C"
            disabled={isSaving}
          />
        </label>
      </div>
    {/if}
    <div class="editor-row">
      <label>
        <span class="field-label">F (斜率)</span>
        <input
          type="text"
          bind:value={f}
          class="field-input"
          placeholder="如 0.5, 1.0, 0.01"
          disabled={isSaving}
        />
      </label>
      <label>
        <span class="field-label">OFFSET</span>
        <input
          type="text"
          bind:value={offset}
          class="field-input"
          placeholder="如 0, -273.15, 10"
          disabled={isSaving}
        />
      </label>
      <label>
        <span class="field-label">Unit</span>
        <input
          type="text"
          bind:value={unit}
          class="field-input"
          placeholder="如 °C, rpm, ms"
          disabled={isSaving}
        />
      </label>
    </div>
    {#if nameError}
      <p class="error-text">{nameError}</p>
    {:else if typeof coeffError === 'string' && f.trim() !== '' && offset.trim() !== ''}
      <p class="error-text">{coeffError}</p>
    {/if}
  {/if}
{/snippet}

{#if single && originalValues}
  <div class="editor">
    <div class="editor-header">
      <span class="label">编辑:</span>
      <span class="var-name">{originalValues.name}</span>
    </div>

    <div class="editor-row">
      <label>
        <span class="field-label">名称</span>
        <input
          type="text"
          bind:value={editBuffer.name}
          class="field-input"
          disabled={isSaving}
        />
      </label>
      <label>
        <span class="field-label">地址</span>
        <input
          type="text"
          bind:value={editBuffer.address}
          class="field-input"
          placeholder="0x..."
          disabled={isSaving}
        />
      </label>
    </div>

    <div class="editor-row">
      <label>
        <span class="field-label">数据类型</span>
        <select bind:value={editBuffer.data_type} class="field-select" disabled={isSaving}>
          {#each A2L_TYPES as t}
            <option value={t}>{t}</option>
          {/each}
        </select>
      </label>
      <label>
        <span class="field-label">字节序</span>
        <select bind:value={editBuffer.byte_order} class="field-select" disabled={isSaving}>
          <option value="little">小端</option>
          <option value="big">大端</option>
        </select>
      </label>
      <label>
        <span class="field-label">BIT_MASK</span>
        <input
          type="text"
          bind:value={editBuffer.bit_mask}
          class="field-input"
          placeholder="0x... (可选)"
          disabled={isSaving}
        />
      </label>
    </div>
    {#if !originalByteOrderExplicit}
      <p class="hint-text">字节序没有显式写在变量块里，当前按 A2L 的默认显示；改动并保存后才写入 BYTE_ORDER</p>
    {/if}

    <div class="section-divider">
      <span class="section-label">线性转换 (COMPU_METHOD)</span>
    </div>

    <div class="conversion-toggle-row">
      <label class="toggle-label">
        <input
          type="checkbox"
          class="toggle-checkbox"
          checked={conversionOn}
          onchange={handleConversionToggle}
          disabled={isSaving}
        />
        <span>启用转换</span>
      </label>
      {#if originalConversion?.nonLinear}
        <span class="nonlinear-hint">
          当前为{conversionTypeLabel(originalConversion.nonLinear)}转换{originalConversion.pairCount ? `（${originalConversion.pairCount} 项）` : ''}，保持关闭保存不会改动它；开启并保存将替换为线性转换
        </span>
      {/if}
    </div>

    {#if conversionOn}
      {@render conversionPicker()}
      {#if sharedHint}
        <p class="hint-text">{sharedHint}</p>
      {/if}
    {:else if !originalConversion?.nonLinear}
      <p class="hint-text">未启用转换，物理值 = 原始值</p>
    {/if}

    <div class="editor-actions">
      <button
        class="btn btn-primary"
        onclick={handleSave}
        disabled={!canSave || isSaving}
      >
        {#if isSaving}
          保存中...
        {:else}
          💾 保存
        {/if}
      </button>
    </div>
  </div>
{:else if selectedVariables.length > 1}
  <div class="editor">
    <div class="editor-header">
      <span class="label">批量设置:</span>
      <span class="var-name">已选中 {batchInfo.total} 个变量，保存后对所有选中变量生效</span>
    </div>

    <div class="conversion-toggle-row radio-row">
      <label class="toggle-label">
        <input type="radio" class="toggle-checkbox" name="batch-mode" value="linear" bind:group={batchMode} disabled={isSaving} />
        <span>设置为线性转换</span>
      </label>
      <label class="toggle-label">
        <input type="radio" class="toggle-checkbox" name="batch-mode" value="off" bind:group={batchMode} disabled={isSaving} />
        <span>关闭转换（物理值 = 原始值）</span>
      </label>
    </div>

    {#if batchMode === 'linear'}
      {@render conversionPicker()}
      {#if batchInfo.linear > 0}
        <p class="notice">其中 {batchInfo.linear} 个变量已有线性转换，保存后会被替换。</p>
      {/if}
    {:else if batchInfo.linear > 0}
      <p class="notice">其中 {batchInfo.linear} 个变量已有线性转换，保存后会被关闭。</p>
    {/if}
    {#if batchInfo.readOnly > 0}
      <p class="notice">其中 {batchInfo.readOnly} 个变量的转换是文字表或不支持的类型，不会改动。</p>
    {/if}

    <div class="editor-actions">
      <button
        class="btn btn-primary"
        onclick={handleBatchSave}
        disabled={!canSave || isSaving}
      >
        {#if savingKind === 'conversion'}
          保存中...
        {:else}
          💾 保存
        {/if}
      </button>
    </div>

    <div class="section-divider">
      <span class="section-label">字节序 (BYTE_ORDER)</span>
    </div>

    <div class="editor-row byte-order-row">
      <label>
        <span class="field-label">字节序</span>
        <select class="field-select" bind:value={batchByteOrder} disabled={isSaving}>
          <option value="">— 选择 —</option>
          <option value="little">小端</option>
          <option value="big">大端</option>
        </select>
      </label>
      <button
        class="btn"
        onclick={handleBatchByteOrder}
        disabled={batchByteOrderTargets === 0 || isSaving}
      >
        {#if savingKind === 'byteOrder'}
          应用中...
        {:else}
          应用到选中变量
        {/if}
      </button>
    </div>
    <p class="notice">只写入 BYTE_ORDER，BIT_MASK 等其他属性不动；已经是所选字节序的变量跳过。</p>
  </div>
{:else}
  <div class="editor placeholder">
    <span class="placeholder-text">未选中变量</span>
    <span class="placeholder-hint">从上方列表选择一个变量进行编辑</span>
  </div>
{/if}

{#if editingRule}
  <EditRuleDialog name={editingRule} onclose={() => (editingRule = null)} />
{/if}

<style>
  .editor {
    height: 100%;
    overflow-y: auto;
    padding: 8px 12px;
    background: var(--bg);
    border-top: 1px solid var(--border);
  }

  .editor.placeholder {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    min-height: 80px;
    color: var(--text-muted);
  }

  .placeholder-text {
    font-size: 13px;
  }

  .placeholder-hint {
    font-size: 11px;
    margin-top: 4px;
    opacity: 0.7;
  }

  .editor-header {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 8px;
  }

  .editor-header .label {
    font-size: 11px;
    color: var(--text-muted);
  }

  .editor-header .var-name {
    font-family: monospace;
    font-size: 12px;
    font-weight: 500;
  }

  .editor-row {
    display: flex;
    gap: 12px;
    margin-bottom: 6px;
  }

  .editor-row label {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
  }

  /* 批量改字节序：下拉框不撑满整行，按钮跟在后面 */
  .editor-row.byte-order-row label {
    flex: 0 1 260px;
  }

  .field-label {
    font-size: 11px;
    color: var(--text-muted);
    min-width: 50px;
  }

  .field-input, .field-select {
    flex: 1;
    min-width: 0;
    padding: 4px 8px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 4px;
    color: var(--text);
    font-size: 12px;
    font-family: monospace;
  }

  .field-input:disabled, .field-select:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }

  .field-input:focus, .field-select:focus {
    outline: none;
    border-color: var(--accent);
  }

  .field-select {
    cursor: pointer;
  }

  .rule-readonly {
    display: flex;
    gap: 14px;
    margin: 0 0 6px 56px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .rule-readonly b {
    color: var(--text);
    font-family: monospace;
    font-weight: 500;
  }

  .btn-link {
    background: none;
    border: none;
    color: var(--accent);
    cursor: pointer;
    font-size: 11px;
    padding: 0 4px;
    white-space: nowrap;
  }

  .btn-link:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .editor-actions {
    display: flex;
    gap: 8px;
    margin-top: 8px;
  }

  .btn {
    padding: 4px 12px;
    border-radius: 4px;
    font-size: 12px;
    cursor: pointer;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
  }

  .btn:hover:not(:disabled) {
    background: var(--bg-hover);
  }

  .btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .btn-primary {
    background: var(--accent);
    border-color: var(--accent);
    color: white;
  }

  .btn-primary:hover:not(:disabled) {
    opacity: 0.9;
    background: var(--accent);
  }

  .section-divider {
    display: flex;
    align-items: center;
    margin: 8px 0 6px 0;
    padding-top: 4px;
    border-top: 1px dashed var(--border);
  }

  .section-label {
    font-size: 10px;
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .conversion-toggle-row {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-bottom: 6px;
    flex-wrap: wrap;
  }

  .radio-row {
    gap: 16px;
  }

  .toggle-label {
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 12px;
    cursor: pointer;
    user-select: none;
  }

  .toggle-checkbox {
    accent-color: var(--accent);
    width: 14px;
    height: 14px;
    cursor: pointer;
  }

  .nonlinear-hint {
    font-size: 11px;
    color: var(--text-muted);
  }

  .hint-text {
    font-size: 11px;
    color: var(--text-muted);
    margin: 0 0 6px 0;
    opacity: 0.8;
  }

  .notice {
    font-size: 11px;
    color: var(--text-muted);
    margin: 0 0 6px 0;
    opacity: 0.9;
  }

  .error-text {
    font-size: 11px;
    color: #f44336;
    margin: 0 0 6px 0;
  }
</style>
