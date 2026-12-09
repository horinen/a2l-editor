<script lang="ts">
  import { showHelpDialog } from '$lib/stores';

  function close() {
    showHelpDialog.set(false);
  }
</script>

{#if $showHelpDialog}
  <div class="overlay" onclick={close} role="dialog" aria-modal="true">
    <div class="dialog" onclick={(e) => e.stopPropagation()}>
      <div class="header">
        <h2>A2L Editor 操作手册</h2>
        <button class="close-btn" onclick={close}>✕</button>
      </div>
      
      <div class="content">
        <section>
          <h3>快速开始</h3>
          <ol>
            <li><strong>打开文件</strong>: 文件 → 打开 ELF（或直接打开数据包）</li>
            <li><strong>选择 A2L</strong>: 点击"选择目标 A2L"按钮</li>
            <li><strong>搜索变量</strong>: 在搜索框输入关键词</li>
            <li><strong>添加变量</strong>: 右键选中变量 → 添加为观测变量/标定变量</li>
          </ol>
        </section>

        <section>
          <h3>选择与排序</h3>
          <ul>
            <li><strong>单选</strong>: 单击变量行</li>
            <li><strong>多选 (Ctrl)</strong>: 按住 Ctrl + 单击</li>
            <li><strong>范围选择 (Shift)</strong>: 按住 Shift + 单击</li>
            <li><strong>全选</strong>: Ctrl + A，选中列表里当前显示的全部变量</li>
            <li><strong>键盘导航</strong>: ↑↓ 方向键</li>
            <li><strong>单列排序</strong>: 点击列头</li>
            <li><strong>多列排序</strong>: Shift + 点击列头（数字表示优先级）</li>
          </ul>
        </section>

        <section>
          <h3>添加变量</h3>
          <ul>
            <li><strong>从 ELF 添加</strong>: 右键选中变量 → 添加为观测变量/标定变量</li>
            <li><strong>手动添加</strong>: 点击 A2L 面板搜索栏右侧 ➕ 按钮，输入变量信息</li>
            <li>手动添加需填写：变量名、地址（十六进制）、数据类型</li>
            <li><strong>Excel 批量导入</strong>: 📤 导出模板 → 填写 → 📥 导入。表头需含 名称 / link / 变量类型（观测或标定），link 匹配 ELF 符号，同名变量覆盖</li>
          </ul>
        </section>

        <section>
          <h3>编辑与复制</h3>
          <ul>
            <li><strong>编辑变量</strong>: 在 A2L 面板选中单个变量，下方编辑区域修改属性</li>
            <li><strong>复制名称</strong>: 右键变量 → 复制名称</li>
            <li><strong>复制地址</strong>: 右键变量 → 复制地址</li>
            <li><strong>删除变量</strong>: 右键变量 → 删除变量</li>
            <li><strong>调整编辑区高度</strong>: 拖拽编辑区域上方的分隔条</li>
            <li><strong>调整列宽</strong>: 拖拽列标题之间的分隔线</li>
          </ul>
        </section>

        <section>
          <h3>搜索与排序进阶</h3>
          <p>搜索框支持锚点语法（大小写不敏感）：</p>
          <table>
            <thead>
              <tr><th>输入</th><th>匹配方式</th></tr>
            </thead>
            <tbody>
              <tr><td><code>keyword</code></td><td>包含匹配（默认）</td></tr>
              <tr><td><code>^keyword</code></td><td>前缀匹配（以…开头）</td></tr>
              <tr><td><code>keyword$</code></td><td>后缀匹配（以…结尾）</td></tr>
              <tr><td><code>^keyword$</code></td><td>精确匹配</td></tr>
            </tbody>
          </table>
          <ul>
            <li><strong>自然排序</strong>: 搜索框右侧 <code>Aa</code> / <code>1a</code> 按钮切换。自然序按数值比较（v1, v2, v10），字典序逐字符比较（v1, v10, v2）</li>
            <li>两个面板（A2L / ELF）排序模式各自独立</li>
            <li><strong>结果很多时</strong>: 匹配结果超过 10000 个，列表只显示排在前面的 10000 行，底部提示"显示前 10,000 / N 个结果"。搜索仍然覆盖文件里的全部变量，换个更具体的词，或用 <code>^</code>、<code>$</code> 缩小范围</li>
          </ul>
        </section>

        <section>
          <h3>线性转换 (COMPU_METHOD)</h3>
          <p>选中变量后，在下方编辑区的「线性转换」区块设置。只支持线性转换（物理值 = F × 原始值 + OFFSET）：</p>
          <ul>
            <li><strong>启用转换</strong>: 勾选后在「规则」下拉框里选择：已有的规则、手动填系数（自动起名）、或 ➕ 新建规则（自己起名）。保存只影响当前变量</li>
            <li><strong>批量</strong>: Ctrl / Shift 多选后，下方变成批量设置，对选中的所有变量生效。已有线性转换的会被替换，挂文字表或不支持类型的会跳过</li>
            <li><strong>修改规则本身</strong>: 下拉框选中规则后点「✏️ 修改这条规则」，所有用它的变量一起变</li>
            <li><strong>关闭开关保存</strong>: 写入 NO_COMPU_METHOD，物理值 = 原始值</li>
            <li><strong>文字表/插值表</strong>: 变量挂着这类转换或不支持的类型时会提示项数，不会被改动；对单个变量勾选并保存会替换为线性转换</li>
          </ul>
        </section>

        <section>
          <h3>更新 A2L 地址</h3>
          <p>ELF 重新编译后地址变化时使用。</p>
          <ul>
            <li>入口: 文件 → 🔄 更新 A2L 地址</li>
            <li>按变量名在 ELF 中查找，找到则更新地址，找不到则跳过（不删除）</li>
          </ul>
        </section>

        <section>
          <h3>最近文件与自动加载</h3>
          <ul>
            <li><strong>最近列表</strong>: 文件菜单中 ELF / A2L 各显示最近 5 条，点击快速加载，底部可清除记录</li>
            <li><strong>启动恢复</strong>: 自动恢复上次打开的 ELF 和 A2L，失效文件自动移除</li>
            <li><strong>记忆目录</strong>: 打开对话框自动定位到上次目录</li>
          </ul>
        </section>

        <section>
          <h3>数据包系统</h3>
          <p>每个 ELF 对应一个 <code>.a2ldata</code> 文件，与 ELF 同目录存放。</p>
          <ul>
            <li>首次打开 ELF 需要生成数据包（解析约 160 秒）</li>
            <li>后续加载只需约 150 毫秒</li>
            <li>可直接打开数据包文件，无需 ELF 源文件</li>
            <li>可通过"重新生成缓存"更新数据包</li>
          </ul>
        </section>

        <section>
          <h3>变量类型说明</h3>
          <ul>
            <li><strong>观测变量 (MEASUREMENT)</strong>: 只读，用于监控变量值</li>
            <li><strong>标定变量 (CHARACTERISTIC)</strong>: 可写，用于标定参数</li>
          </ul>
        </section>

        <section>
          <h3>支持的类型</h3>
          <table>
            <thead>
              <tr><th>DWARF 类型</th><th>A2L 类型</th><th>大小</th></tr>
            </thead>
            <tbody>
              <tr><td>uint8_t, char</td><td>UBYTE</td><td>1</td></tr>
              <tr><td>int8_t</td><td>SBYTE</td><td>1</td></tr>
              <tr><td>uint16_t</td><td>UWORD</td><td>2</td></tr>
              <tr><td>int16_t</td><td>SWORD</td><td>2</td></tr>
              <tr><td>uint32_t</td><td>ULONG</td><td>4</td></tr>
              <tr><td>int32_t</td><td>SLONG</td><td>4</td></tr>
              <tr><td>uint64_t</td><td>A_UINT64</td><td>8</td></tr>
              <tr><td>int64_t</td><td>A_INT64</td><td>8</td></tr>
              <tr><td>float</td><td>FLOAT32_IEEE</td><td>4</td></tr>
              <tr><td>double</td><td>FLOAT64_IEEE</td><td>8</td></tr>
            </tbody>
          </table>
        </section>

        <section>
          <h3>主题切换</h3>
          <p>点击右上角 🎨 按钮切换主题：Dark / Light / Midnight / Ocean（自动保存）</p>
        </section>

        <section>
          <h3>字节序 (BYTE_ORDER)</h3>
          <p>字节序是每个变量自己的属性，写在变量块里的 <code>BYTE_ORDER</code>（<code>MSB_LAST</code> 是小端，<code>MSB_FIRST</code> 是大端）。</p>
          <ul>
            <li><strong>导出的变量</strong>: 自动取 ELF 自己的字节序，每个变量都显式写入</li>
            <li><strong>修改单个变量</strong>: 编辑区域的「字节序」下拉框。保存只写入这一行，BIT_MASK 等其他属性不动</li>
            <li><strong>批量</strong>: 多选后在「字节序」区块选择并应用到选中变量，和转换设置的保存互不影响；已经是所选字节序的变量跳过</li>
            <li><strong>文件默认</strong>: 变量块里没写字节序的，按 A2L 模块级默认（MOD_COMMON 里的 BYTE_ORDER）显示，都没声明时按小端</li>
            <li><strong>不一致提示</strong>: A2L 声明的默认字节序和 ELF 不一致时，状态栏在加载信息后提示，不会自动改动任何变量</li>
          </ul>
        </section>
      </div>
    </div>
  </div>
{/if}

<style>
  .overlay {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.6);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 2000;
  }

  .dialog {
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 12px;
    width: 90%;
    max-width: 600px;
    max-height: 80vh;
    display: flex;
    flex-direction: column;
    box-shadow: 0 8px 32px rgba(0, 0, 0, 0.4);
  }

  .header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 16px 20px;
    border-bottom: 1px solid var(--border);
  }

  .header h2 {
    margin: 0;
    font-size: 18px;
  }

  .close-btn {
    background: none;
    border: none;
    color: var(--text);
    cursor: pointer;
    font-size: 20px;
    padding: 4px 8px;
  }

  .close-btn:hover {
    background: var(--bg-hover);
    border-radius: 4px;
  }

  .content {
    padding: 20px;
    overflow-y: auto;
  }

  section {
    margin-bottom: 20px;
  }

  section:last-child {
    margin-bottom: 0;
  }

  h3 {
    margin: 0 0 10px 0;
    font-size: 15px;
    color: var(--accent);
  }

  ol, ul {
    margin: 0;
    padding-left: 20px;
  }

  li {
    margin-bottom: 6px;
    line-height: 1.5;
  }

  p {
    margin: 0 0 10px 0;
    line-height: 1.5;
  }

  code {
    background: var(--bg-hover);
    padding: 2px 6px;
    border-radius: 4px;
    font-family: monospace;
  }

  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 13px;
  }

  th, td {
    padding: 8px 12px;
    text-align: left;
    border-bottom: 1px solid var(--border);
  }

  th {
    background: var(--bg-hover);
    font-weight: 500;
  }
</style>
