editing-title = C6 · 原生文本输入验收
editing-intro = 使用原子 TextInput，以及 Field/TextArea 多行示例。Tab 切换焦点；F2 在不移走焦点的情况下切换密码显隐，F3 切换右下字段的输入用途，F4 恢复主密码的演示内容。
editing-reveal = 显示密码 · F2
editing-hide = 隐藏密码 · F2
editing-purpose = 切换输入用途 · F3
editing-reset = 恢复主密码 · F4
editing-normal = ① 普通文本 · 可粘贴以检查剪贴板
editing-password = ② 密码 · 外部模型，显隐不重建模型
editing-pin = ③ PIN · 用途提示，不是数字过滤
editing-han = ④ 仅汉字提交 · 拼音预编辑不受过滤
editing-multiline = ⑤ 多行密码 · 保留换行，可滚动及拖选
editing-native-purpose = ⑥ 原生输入用途 · F3 循环，保留内容
editing-placeholder = 输入中文、长文字或粘贴文本…
editing-han-placeholder = 输入拼音并提交汉字；拉丁字母提交应拒绝
editing-checklist = 验收顺序：
    1. 普通框输入拼音并提交，检查候选位置；用 Tab 在普通框与密码框之间切换。
    2. 密码每个字素一个圆点：汉字、组合音标、ZWJ emoji；拖选与方向键应对齐。
    3. 密码内按 F2 显隐：值、选区和撤销历史保持；组合输入取消，不留下旧拼音。
    4. 密码及 PIN 在显示时仍禁止 Ctrl+C / Ctrl+X，剪切不删字；粘贴和撤销仍正常。
    5. 双击密码应全选；Ctrl+方向键 / Backspace / Delete 将密码整体视为一个词。
    6. 多行框继续输入、滚轮滚动、拖选越界；汉字过滤框只校验最终提交，不校验拼音。
editing-warning = 仅输入测试数据，不要输入真实密码。日志不记录输入正文；原生用途是键盘/输入法提示，不保证桌面输入法有可见变化。
