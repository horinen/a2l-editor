<script lang="ts">
  import { get } from 'svelte/store';
  import { fly, fade } from 'svelte/transition';
  import { linearRules, parseCoeffs, updateLinearRule } from '$lib/conversionRules';
  import { statusMessage } from '$lib/stores';

  let { name, onclose }: { name: string; onclose: () => void } = $props();

  const rule = get(linearRules).find((r) => r.name === name) ?? null;
  let f = $state(rule ? String(rule.f) : '');
  let offset = $state(rule ? String(rule.offset) : '');
  let unit = $state(rule?.unit ?? '');
  let isSaving = $state(false);
  let error = $state('');

  async function handleSave() {
    const parsed = parseCoeffs(f, offset);
    if (typeof parsed === 'string') {
      error = parsed;
      return;
    }
    isSaving = true;
    try {
      await updateLinearRule(name, parsed.f, parsed.offset, unit.trim());
      statusMessage.set(`✅ 已修改规则 ${name}`);
      onclose();
    } catch (e) {
      error = `保存失败: ${e}`;
    }
    isSaving = false;
  }

  function handleKeydown(e: KeyboardEvent) {
    if (e.key === 'Escape') onclose();
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<div
  class="overlay"
  onclick={(e) => {
    // 只响应点到遮罩自身的点击，点到对话框内部不算
    if (e.target === e.currentTarget) onclose();
  }}
  role="dialog"
  aria-modal="true"
  tabindex="-1"
  transition:fade={{ duration: 100 }}
>
  <div class="dialog" transition:fly={{ duration: 150, y: -20 }}>
    <div class="dialog-header">
      <h3>✏️ 修改规则 <code>{name}</code></h3>
      <button class="close-btn" onclick={onclose} disabled={isSaving}>✖</button>
    </div>

    <div class="dialog-body">
      <p class="hint">修改的是规则本身，不是某个变量。</p>
      <div class="form-row">
        <label class="form-label">
          <span class="label-text">F (斜率)</span>
          <input type="text" class="form-input" bind:value={f} disabled={isSaving} />
        </label>
        <label class="form-label">
          <span class="label-text">OFFSET</span>
          <input type="text" class="form-input" bind:value={offset} disabled={isSaving} />
        </label>
      </div>
      <div class="form-row">
        <label class="form-label">
          <span class="label-text">Unit</span>
          <input type="text" class="form-input" bind:value={unit} placeholder="如 °C, rpm, ms" disabled={isSaving} />
        </label>
      </div>
      <p class="notice">⚠ 有 {rule?.refCount ?? 0} 个变量在用这条规则，保存后它们都会跟着变。</p>
      {#if !rule}
        <p class="error">没找到这条规则，无法修改。</p>
      {:else if error}
        <p class="error">{error}</p>
      {/if}
    </div>

    <div class="dialog-footer">
      <button class="btn" onclick={onclose} disabled={isSaving}>取消</button>
      <button class="btn primary" onclick={handleSave} disabled={isSaving || !rule}>
        {isSaving ? '保存中...' : '💾 保存'}
      </button>
    </div>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.5);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 1500;
  }

  .dialog {
    min-width: 360px;
    max-width: 440px;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: 0 8px 32px rgba(0, 0, 0, 0.4);
  }

  .dialog-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 16px;
    border-bottom: 1px solid var(--border);
  }

  .dialog-header h3 {
    margin: 0;
    font-size: 14px;
  }

  .dialog-header code {
    font-family: monospace;
    color: var(--accent);
  }

  .close-btn {
    background: none;
    border: none;
    color: var(--text-muted);
    cursor: pointer;
    font-size: 16px;
    padding: 4px 8px;
    border-radius: 4px;
  }

  .close-btn:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text);
  }

  .dialog-body {
    padding: 12px 16px;
  }

  .hint {
    margin: 0 0 10px 0;
    font-size: 12px;
    color: var(--text-muted);
  }

  .form-row {
    display: flex;
    gap: 12px;
    margin-bottom: 8px;
  }

  .form-label {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .label-text {
    font-size: 11px;
    color: var(--text-muted);
    min-width: 50px;
    white-space: nowrap;
  }

  .form-input {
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

  .form-input:focus {
    outline: none;
    border-color: var(--accent);
  }

  .form-input:disabled {
    opacity: 0.6;
  }

  .notice {
    margin: 4px 0 0 0;
    font-size: 12px;
    color: var(--text-muted);
  }

  .error {
    margin: 6px 0 0 0;
    font-size: 12px;
    color: #f44336;
  }

  .dialog-footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px 16px;
    border-top: 1px solid var(--border);
  }

  .btn {
    padding: 6px 16px;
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

  .btn.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: white;
  }

  .btn.primary:hover:not(:disabled) {
    opacity: 0.9;
  }
</style>
