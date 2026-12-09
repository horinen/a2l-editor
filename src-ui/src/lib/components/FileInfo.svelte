<script lang="ts">
  import { elfPath, elfFileName, elfTotalCount, packagePath, a2lPath, a2lTotalCount, isLoading, showGenerateDialog } from '$lib/stores';
  import { open } from '@tauri-apps/plugin-dialog';
  import { loadElf, loadPackage, loadA2l, searchElfEntries } from '$lib/commands';
  import { elfEntries, a2lNames, statusMessage } from '$lib/stores';
  import { reloadA2lList } from '$lib/a2lList';
  import { addRecentElfFile, addRecentA2lFile, getLastElfDir, getLastA2lDir } from '$lib/recentFiles';
  import { handleStalePackage } from '$lib/stalePackage';

  async function handleImportElf() {
    const selected = await open({
      multiple: false,
      filters: [{ name: 'ELF', extensions: ['elf', 'out', 'axf'] }],
      defaultPath: getLastElfDir()
    });
    if (selected) {
      isLoading.set(true);
      statusMessage.set('⏳ 正在加载...');
      try {
        const result = await loadElf(selected as string);
        if (result.status === 'stale') {
          // 缓存过期：弹出带原因提示的生成对话框
          handleStalePackage(result);
          addRecentElfFile(selected as string, (selected as string).split('/').pop() || '');
        } else {
          elfPath.set(selected as string);
          elfFileName.set(result.meta.file_name);
          elfTotalCount.set(result.entry_count);
          packagePath.set((selected as string) + '.a2ldata');
          const entries = await searchElfEntries('', 0, 10000);
          elfEntries.set(entries);
          const name = (selected as string).split('/').pop() || '';
          addRecentElfFile(selected as string, name);
          statusMessage.set(`✅ 已加载 ${result.entry_count} 个条目`);
        }
      } catch (e) {
        statusMessage.set(`❌ 加载失败: ${e}`);
        if (String(e).includes('数据包不存在')) {
          elfPath.set(selected as string);
          elfFileName.set((selected as string).split('/').pop() || '');
          const name = (selected as string).split('/').pop() || '';
          addRecentElfFile(selected as string, name);
          showGenerateDialog.set(true);
        }
      }
      isLoading.set(false);
    }
  }

  async function handleImportPackage() {
    const defaultDir = $elfPath || undefined;
    const selected = await open({
      multiple: false,
      filters: [{ name: 'A2L Data', extensions: ['a2ldata'] }],
      defaultPath: defaultDir
    });
    if (selected) {
      isLoading.set(true);
      try {
        const result = await loadPackage(selected as string);
        if (result.status === 'stale') {
          // 缓存过期：弹出带原因提示的生成对话框
          handleStalePackage(result);
        } else {
          packagePath.set(selected as string);
          elfPath.set(result.meta.elf_path || null);
          elfFileName.set(result.meta.file_name);
          elfTotalCount.set(result.entry_count);
          const entries = await searchElfEntries('', 0, 10000);
          elfEntries.set(entries);
          statusMessage.set(`✅ 已加载 ${result.entry_count} 个条目`);
        }
      } catch (e) {
        statusMessage.set(`❌ 加载失败: ${e}`);
      }
      isLoading.set(false);
    }
  }

  async function handleImportA2l() {
    const selected = await open({
      multiple: false,
      filters: [{ name: 'A2L', extensions: ['a2l'] }],
      defaultPath: getLastA2lDir()
    });
    if (selected) {
      isLoading.set(true);
      try {
        const result = await loadA2l(selected as string);
        a2lPath.set(selected as string);
        a2lNames.set(new Set(result.existing_names));
        a2lTotalCount.set(result.variable_count);
        await reloadA2lList();
        const name = (selected as string).split('/').pop() || '';
        addRecentA2lFile(selected as string, name);
        statusMessage.set(`✅ 已加载目标 A2L (${result.variable_count} 个变量)`);
      } catch (e) {
        statusMessage.set(`❌ 加载 A2L 失败: ${e}`);
      }
      isLoading.set(false);
    }
  }

  function formatPath(path: string | null): string {
    if (!path) return '未选择';
    const parts = path.split('/');
    return parts[parts.length - 1] || path;
  }

  let elfDisplay = $derived($elfPath 
    ? `${formatPath($elfPath)} (${$elfTotalCount?.toLocaleString() ?? '0'} 条目)` 
    : '未选择');
  
  let packageDisplay = $derived($packagePath ? formatPath($packagePath) : '未选择');
  
  let a2lDisplay = $derived($a2lPath 
    ? `${formatPath($a2lPath)} (${$a2lTotalCount?.toLocaleString() ?? '0'} 个变量)` 
    : '未选择');
</script>

<div class="file-info">
  <div class="row">
    <span class="icon">📂</span>
    <span class="label">ELF:</span>
    <span class="value" class:empty={!$elfPath}>{elfDisplay}</span>
    <button class="import-btn" onclick={handleImportElf}>导入</button>
  </div>
  <div class="row">
    <span class="icon">📦</span>
    <span class="label">数据包:</span>
    <span class="value" class:empty={!$packagePath}>{packageDisplay}</span>
    <button class="import-btn" onclick={handleImportPackage}>导入</button>
  </div>
  <div class="row">
    <span class="icon">📄</span>
    <span class="label">A2L:</span>
    <span class="value" class:empty={!$a2lPath}>{a2lDisplay}</span>
    <button class="import-btn" onclick={handleImportA2l}>导入</button>
  </div>
</div>

<style>
  .file-info {
    padding: 8px 16px;
    background: var(--bg);
    border-bottom: 1px solid var(--border);
    font-size: 13px;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 0;
  }

  .icon {
    width: 20px;
  }

  .label {
    min-width: 50px;
    color: var(--text-muted);
  }

  .value {
    flex: 1;
    font-family: monospace;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .value.empty {
    color: var(--text-muted);
  }

  .import-btn {
    padding: 4px 12px;
    background: var(--accent);
    border: none;
    border-radius: 4px;
    color: white;
    cursor: pointer;
    font-size: 12px;
  }

  .import-btn:hover {
    opacity: 0.9;
  }
</style>
