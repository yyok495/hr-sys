# HR_SYS 二期界面分册 —— 第 1 步 月度工资表（可编辑表格、四个页面、对话框、测试）

> 日期：2026-12-22（2026-12-21 起草；同日按交叉评审第 1 轮的 2 条意见、第 2 轮的 2 条意见和总纲 8.6 回改，又按第 3 轮的 2 条意见和总纲 8.7 回改（移出名单按 `joined_by`、期初累计数被拒时按工号选中人、封账框的"上个月还没封账"和"去封 ×× 月"、新建月份的读法、小验证不投递鼠标消息）——小验证并进 `spikes/p0-validation`、导航和公共函数的归属、叠画测试归各包、新建月份的预填、移出名单、同期的横幅、税款差额与整批登记、导入预览里提醒和错误分级、封账的本月 / 上个月对比与 8 条拦住原因、复算 / 粘贴 / 导入预览的新字段、导出的建议文件名、期初累计数向导的提醒；总纲 8.4 裁定过的缺口在 8.1 里逐条写了结果）　　状态：**开发方案分册，待评审**。它是 `docs/phase2-dev-plan.md`（下文记作"总纲"）带出的界面分册，覆盖总纲第四章的 WP0、WP20～WP32、WP34～WP36；层与层之间的契约以总纲第三章为准，本分册不改它，发现的缺口汇总在第八章。
> 依据：项目规范 `AGENTS.md`（第 10 节的 GPUI 约定逐条对照，第 11 节界面约定）；二期工作方案 `docs/phase2-plan.md`（记作"二期方案"，引用它的节号）；一期设计方案 `docs/phase1-design.md` 5.8 节（视觉风格，记作"一期设计方案"）；第 0 期验证报告 `docs/p0-validation.md`；`crates/hr-ui` 现有代码和测试；同批写出的三份分册草稿——`docs/phase2-dev/service.md`（记作"服务分册"）、`domain.md`（记作"领域分册"）、`delivery.md`（记作"交付分册"）。三份都和本分册一样待评审；本分册对照过它们的展示结构、校验顺序和信号（对不上的地方记在第八章），层与层之间仍以总纲为准。
> 组件库的 API 只信本机源码。引用记法：组件库 `gpui-component-1.0.0` 的源码记作 `组件库 src/table/state.rs:91`；基础层 `gpui-base-1.0.0` 记作 `base src/root.rs:44`；引擎 `gpui-0.3.0` 记作 `引擎 src/elements/uniform_list.rs:150`。它们都在本机 `~/.cargo/registry/src/mirrors.aliyun.com-*/` 下。
> 编写本分册时**没有运行任何构建或测试**，没有打开 `data/` 和 `target/release/演示版`，没有改动任何已有文件，只新建了本文件。文中"未核实"的地方，施工前要先核实（汇总在 8.2 节）。界面上的尺寸是按一期各页的实测推算的**估算**，以真实窗口截图为准（无头测试里中文字形比真实窗口窄，`AGENTS.md` 第 10 节）。
> 文中出现的金额都是说明用的数，不是任何人的真实工资；示例里的人名一律写"某"，证件号写 `***`。
> 业务口径一律按总纲 1.4 的**默认口径**（即二期方案第 10 章的建议答案）；写到依赖某一条口径的地方，注明"默认口径问题 N"。答复不同时按总纲 1.4 的表处理，本分册的版面不推翻。

## 〇、读法与通用约定

### 0.1 本分册和工作包的对应

| 工作包 | 本分册的章节 | 新增 / 修改的文件（总纲 4.2） |
|---|---|---|
| WP0 可编辑表格小验证 | 第四章、第三章的 3.5 | `spikes/p0-validation/src/editable.rs`、`src/editable_main.rs`、`tests/editable_grid.rs`；修改它的 `Cargo.toml`、`src/lib.rs`；`docs/phase2-dev/grid-spike.md`、`docs/screenshots/phase2-spike-*.png` |
| WP20 导航与页面登记 | 第一章、2.6 | `src/nav.rs`、`src/pages/pay/mod.rs`、`pages/pay/` 下的空壳；修改 `src/shell.rs`（只改 `go`）、`src/support.rs`（给 `Go` 加变体）、`tests/a11y_ids.rs`（只加四个页面）、`tests/shell.rs` |
| WP21 工资表骨架与月份操作 | 2.1、5.1、5.2、5.4、5.11、5.12 | `pay/payroll.rs`、`payroll/view.rs`、`payroll/dialogs.rs`；把一期的 `export_dir` 挪进 `support.rs` |
| WP22 可编辑表格组件 | 第三章的 3.1～3.3 | `src/editable_grid.rs`；修改 `src/lib.rs`（只加 `pub mod editable_grid;`） |
| WP23 工资表编辑接入 | 2.1.4、5.9、5.10 | `pay/payroll/editing.rs` |
| WP24 封账确认与发放日期更正 | 5.6～5.8 | `pay/payroll/close_dialogs.rs` |
| WP25 税额核对面板 | 2.1.3 的横幅、5.5 | `pay/tax_check.rs` |
| WP26 一次性发放与补差对话框 | 5.3 | `pay/adjustment.rs`；在 `support.rs` 里加多选字段 `pick_many_field` |
| WP27 薪酬标准页面 | 2.2 | `pay/standards.rs`、`standards/view.rs` |
| WP28 薪酬标准批量导入向导 | 2.5 | `pay/standards_import.rs` |
| WP29 个税资料页面 | 2.3 | `pay/tax_data.rs` |
| WP30 工资规则页面 | 2.4 | `pay/rules.rs`、`rules/view.rs` |
| WP31 税率表与扣除标准的结构化编辑器 | 2.4.3 | `pay/tax_table.rs` |
| WP32 工资项目维护 | 2.4.4 | `pay/items.rs` |
| WP34、WP35、WP36 一期的界面改动 | 附录 | 一期的三个界面文件 |

### 0.2 元素编号的约定

沿用一期的做法（`AGENTS.md` 第 10 节"元素编号要显式"）：

- 编号一律是小写英文加连字符；同一屏里不能重复。每个页面有自己的前缀：工资表 `payroll-`、薪酬标准 `std-`、个税资料 `tax-`、工资规则 `rule-`、工资项目 `item-`；对话框里的字段用对话框自己的前缀（5.1 起逐个列出）。
- 自己拼的容器要让测试找得到，就在 `.id(..)` 之后紧接 `.test_support()`（`gpui_kit::TestSupportExt`，正式构建里是空操作）。
- 一行一个的元素把行号拼进编号：`ElementId::from(("pay-included", row_ix))` 或 `ElementId::from(format!("pay-cell-{row}-{col}"))`。表格第 n 行的编号是组件库定的 `("row", n)`（`组件库 src/table/delegate.rs:144`）。
- 字段下面的出错说明用 `widgets::problem_line`，编号是"字段编号-problem"（`crates/hr-ui/src/support.rs:222`）；核对提醒用 `widgets::hint_line`，编号是"字段编号-hint"（`crates/hr-ui/src/support.rs:227`）。
- 组件库写死的编号要知道三处：表格根节点是 `table`（`组件库 src/table/data_table.rs:239`）——同屏多张表靠 `table_fit::host` 那层带表格实体编号的容器区分（`crates/hr-ui/src/table_fit.rs:232-240`）；确认框的两个按钮是 `ok` / `cancel`；提示条（`Alert`）自带的关闭按钮是 `close`，和别的 `close` 重名时要限定范围找（`window.within("提示条的编号").click("close", cx)`）。
- 对话框：`support::form_dialog` 的取消按钮固定是 `dialog-cancel`、内容区固定是 `dialog-body`（`crates/hr-ui/src/support.rs:295`、`:311`）；确认按钮的编号各对话框自己定，列在第五章。自己拼的对话框（带表格的那些）内容区用"<对话框编号>-body"、关闭按钮用"dialog-close"，不复用 `dialog-body` / `dialog-cancel`——同一时刻叠着两层时必撞号（6.1）。

### 0.3 每个页面都要照做的写法

每一条都对应 `AGENTS.md` 第 10 节踩过的坑，评审时逐条对照（总纲 5.1 第 6 条）：

| 要做的事 | 怎么做 | 依据 |
|---|---|---|
| 页头、卡片、卡片标题行 | `widgets::page_header`（大标题加一句说明）、`widgets::card`、`widgets::card_header_actions`（新增在右上） | `crates/hr-ui/src/widgets.rs:20`、`:45`、`:98` |
| 放表格的卡片 | 卡片 `.flex_1().min_h_0()`；表格直接放在 `table_fit::host(..)` 里，外面不再套块容器；横向容器里的一侧写 `.flex_1().min_w_0().h_full()` | `crates/hr-ui/src/table_fit.rs:222`、`crates/hr-ui/src/pages/employees.rs:717`、`:770` |
| 横向容器里的子元素 | 卡片、分栏要自己 `.h_full()`（`h_flex()` 默认纵向居中） | `crates/hr-ui/src/shell.rs:837-843` |
| 滚动容器 | 直接子元素 `.flex_shrink_0()`；要占满高度的表格不包；滚动条用 `overflow_y_scrollbar()`，登记 `.test_support()` 的编号放在外面定高（`flex_1().min_h_0()`）或限高的普通容器上 | `crates/hr-ui/src/pages/parameters/mod.rs:554-561` |
| 横向容器里的长文字 | 文字 `.flex_1().min_w_0()`，图标、按钮 `.flex_shrink_0()` | `crates/hr-ui/src/widgets.rs:380-402` |
| 单元格里的标签 | 套一层 `h_flex()`；标签别放进窄列 | `crates/hr-ui/src/grid.rs:248-251` |
| 控件尺寸 | 按钮、输入框、下拉高 `metrics::CONTROL_HEIGHT`（36px）；表格行高 `ROW_HEIGHT`、表头 `HEADER_ROW_HEIGHT`；单行输入框用 `metrics::standard_input` | `crates/hr-ui/src/metrics.rs:12-16`、`:88` |
| 按钮四级 | 主操作 `.primary()`、次要 `.secondary()` 或 `.ghost()`；实心红 `.danger()` 只用在二次确认的确认键上；页面上的不可逆操作用 `metrics::quiet_danger_button`（平时中性、停上去变红） | `crates/hr-ui/src/metrics.rs:58-81` |
| 表单字段 | 一律经 `Form::new().columns(n).child(..)` 放置 `support::text_field` / `pick_field` / `choice_field` / `date_field` / `month_field`；出错说明带编号 | `crates/hr-ui/src/support.rs:234`、`:589`、`:859`，`support/date_field.rs:156`、`:399` |
| 出错的输入框 | 从 `support::text_input` 取：出错时先 `.focus_bordered(false)`、再 `.id(..)`、再描红 | `crates/hr-ui/src/support.rs:181-191` |
| 清出错提示 | 只认内容改动 `support::content_changed`；保存失败后光标跳到第一个出错的字段 | `crates/hr-ui/src/support.rs:172`，`crates/hr-ui/src/pages/employees/form.rs:525` |
| 对话框里的表单 | `support::form_dialog`（内容区按窗口高度限高、在对话框里滚动） | `crates/hr-ui/src/support.rs:267-320` |
| 二次确认 | `support::confirm(标题, 影响范围逐条, 按钮文字, 是否红色, 回调)`；撤不回来的操作第一条是最要紧的话 | `crates/hr-ui/src/support.rs:117`、`:158` |
| 要填原因的操作 | `ReasonForm::new`（第一条是警示）；撤销类用 `ReasonForm::calm` | `crates/hr-ui/src/support.rs:356`、`:376` |
| 选文件 | `support::pick_files(可否多选)`，不自己填 `prompt` | `crates/hr-ui/src/support.rs:56-73` |
| 提示条 | 组件库 `Alert` 外面套一层 `div().id(..).test_support()`；组件库提示条没有放按钮的位置，要按钮就照外壳的到期提醒横幅把按钮叠放在右端 | `crates/hr-ui/src/shell.rs:695-748` |
| 空状态 | `widgets::empty_state(图标, 标题, 引导, 引导按钮)`；取数失败 `widgets::error_banner` | `crates/hr-ui/src/widgets.rs:435`、`:407` |
| 调服务层 | 成功 / 失败用 `support::success` / `support::failure` 弹通知；`AppError::Issues` 按字段写回表单就地显示，一般性拒绝写在整个表单下面 | `crates/hr-ui/src/pages/employees/actions.rs:167-173` |
| 耗时操作 | 超过约 1 秒的操作（计算、复算、导出）放到后台线程（`cx.background_executor().spawn`，同一期名册导出 `crates/hr-ui/src/pages/roster.rs:494-505`），期间按钮禁用并在旁边画组件库的 `Spinner` | `crates/hr-ui/src/pages/employees/ocr.rs`（在用） |
| 界面测试读状态 | 页面保留"此刻打开着的对话框"的实体字段（`open_*: Option<Entity<..>>`）和只读的取数方法；"触发事件"和"断言结果"分成两次窗口操作 | `crates/hr-ui/src/pages/employees.rs:292-297`、`crates/hr-ui/tests/common/mod.rs:6-7` |

金额和比例：界面不计算任何一格（总纲 3.7），显示一律 `hr_domain::money::format_cents`（带千分位、两位小数，`crates/hr-domain/src/money.rs:41-49`）；没填的格显示次要色的"—"，不显示 0.00；比例、税率在输入框里填的就是存库的小数文本（`0.40`，领域分册的 `parse_ratio` 也只认这种写法，`domain.md` 2.3 节），旁边一句写死的说明（"0.40 表示 40%"）不是算出来的——界面不做任何换算，也不出现比例算式（总纲 5.1 第 5 条）。

### 0.4 用到的组件库组件（都已在本机源码核对）

| 用途 | 组件 | 位置 |
|---|---|---|
| 表格 | `DataTable`、`TableState`、`Column`、`TableDelegate`、`TableEvent` | `组件库 src/table/`，公开导出见 `mod.rs:11-14` |
| 输入框、多行输入 | `Input` / `InputState`、`Textarea` / `TextareaState`，事件 `InputEvent::{Change, PressEnter, Focus, Blur}` | `base src/input/base/state.rs:146-151` |
| 可搜索的下拉（选人） | `SelectState::new(..).searchable(true)` 加 `Select::new(..).placeholder(..)` | `crates/hr-ui/src/pages/status_change.rs:65`、`:449-451` |
| 可搜索的多选框（一次选很多人） | `ComboboxState::new(数据源, 已选下标, window, cx).multiple(true).searchable(true)`，加 `Combobox::new(&state)` 的 `.placeholder(..)`、`.render_trigger(..)`（自己画触发框）、`.footer(..)`（下拉底部的脚）；事件 `ComboboxEvent::{Change, Confirm}`；保存时现读 `selected_values()`，不靠事件记住的值。数据源和选人下拉一样用 `Vec<String>` | `组件库 src/combobox.rs:150`、`:301`、`:307`、`:804`、`:891`、`:901`、`:134-142`、`:313`，`组件库 src/searchable_list/vec.rs:47`；一期没有用过 |
| 日期栏、年月栏 | 项目自己的 `support::date_field` / `month_field`（组件库的日期选择器没有公开导出，`AGENTS.md` 第 10 节） | `crates/hr-ui/src/support/date_field.rs:156`、`:399` |
| 开关、勾选框 | `Switch`（`new(id)`、`checked`、`on_click`、`tooltip`）、`Checkbox` | `组件库 src/switch.rs:37-121`，`base src/checkbox.rs:67-145` |
| 提示条 | `Alert::warning(id, 文字)` / `::error` / `::success` / `::info`，`.title(..)`、`.on_close(..)`，可 `.with_size(..)` | `组件库 src/alert.rs:93-168` |
| 对话框 | `window.open_dialog`、`window.open_alert_dialog`、`close_dialog`、`close_dialog_by_id`、`has_active_dialog` | `组件库 src/window_ext.rs`（`WindowExt`） |
| 步骤条 | `Stepper::new(id).selected_index(n).items(StepperItem::new().child(标题)).on_click(..)` | `组件库 src/stepper/stepper.rs:31-90`，用法 `crates/hr-ui/src/pages/data_import/view.rs:100-103` |
| 键值说明 | `DescriptionList` | `组件库 src/description_list.rs:82-210` |
| 键帽 | `Kbd::label("Ctrl V").appearance(true)` | `组件库 src/kbd.rs:41-63`，用法 `crates/hr-ui/src/shell.rs:617` |
| 标签 | `grid::status_tag(TagKind, 文字)`（柔和样式） | `crates/hr-ui/src/grid.rs:92-102` |
| 读剪贴板 | `cx.read_from_clipboard()`，再 `item.text()` | `spikes/p0-validation/src/app.rs:643` |

图标一律取 `gpui_kit::assets::IconName`（完整图标集，`src/main.rs:23` 用 `AllAssets` 注册）。本分册点到的图标（`Table2`、`HandCoins`、`ReceiptText`、`BadgePercent`、`Pencil`、`Lock`、`Landmark`、`TriangleAlert`、`Undo2`、`Redo2`、`Wallet`、`ChevronLeft`、`ChevronRight`）都按 `gpui-kit-assets-1.0.0/assets/icons/` 里的文件名核对过**存在**（共 1830 个图标文件）；大驼峰的名字由文件名推出来（`gpui-kit-assets-1.0.0/build.rs:22-46`）。画出来的样子**未核实**，看截图。

## 一、导航

### 1.1 "工资"组下的四个页面

总纲 WP20 定了变体名和编号；名称用 HR 的日常用语（`AGENTS.md` 第 11 节）。顺序就是日常使用的顺序：先做工资表，缺什么再去后三页补。

| 顺序 | 页面名称 | `Page` 变体 | 菜单编号 | 图标 | 做完的样子 |
|---|---|---|---|---|---|
| 1 | 工资表 | `Page::Payroll` | `nav-payroll` | `Table2` | 2.1；工资组的首页 |
| 2 | 薪酬标准 | `Page::SalaryStandards` | `nav-salary-standards` | `HandCoins` | 2.2 |
| 3 | 个税资料 | `Page::TaxData` | `nav-tax-data` | `ReceiptText` | 2.3 |
| 4 | 工资规则 | `Page::PayRules` | `nav-pay-rules` | `BadgePercent` | 2.4（工资项目也放在这一页） |

要改的地方（都在 WP20 的归属里，总纲 4.2）：

- `crates/hr-ui/src/nav.rs`：`Page` 枚举加四个变体（`:11-27`）；`group()` 里四个都归"工资"（`:31-46`）；`title()` 加四个名称（`:60-78`）；`home()` 加 `"工资" => Some(Page::Payroll)`（`:81-89`，注释"工资、社保还没有页面"要改）；`id()` 加四个编号（`:92-110`）；`icon()` 加四个图标（`:113-131`）；`NAV_GROUPS` 里"工资"组去掉 `tag: Some("第 2 期")`、`items` 填四个页面（`:174-179`）。"社保"组照旧（`:180-185`）。
- `is_whole_group()`（`nav.rs:50-52`）对四个页面都是假（组里有四个页面），所以左侧是"一级模块 + 四个二级页面"的两级结构，面包屑两级：`工资 / 工资表`。点面包屑的"工资"回到工资表（`crates/hr-ui/src/shell.rs:583-596`：`home` 不再是 `None`，这一项从禁用变成可点）。
- `crates/hr-ui/src/shell.rs` **只改 `go`**（总纲 4.2 把它归 WP20）：给 `Go` 多出来的变体 `Go::SalaryStandard(EmployeeId)` 配一个分支——切到薪酬标准那一页并让页面 `pick(id)` 选中那个人（同一期 `Go::StatusChange` 的做法，`:363-370`；变体本身加在 `crates/hr-ui/src/support.rs`，`Go` 定义在 `:744`，也归 WP20；WP20 先给空壳页留一个空操作的 `pick`，WP27 做成真的，2.2.2）。其余不动：`render_group` 里"空组放灰、不能点"的分支（`:471-485`）对工资组不再触发，走正常的可折叠分组（`:486-503`）；默认只展开当前页面所在的模块、跨组跳转让目标组按"默认展开"重建的机制（`:326-333`、`:449-453`）原样适用；侧栏折叠成图标栏时，四个页面的图标平铺在"工资"这一组里（`:412-424`）。
- `crates/hr-ui/src/pages/mod.rs`：`Pages` 结构加四个实体字段 `payroll`、`salary_standards`、`tax_data`、`pay_rules`（`:31-45`），在 `new` 里建（`:48-83`），在 `view` 里接上（`:121-145`）；需要跳转的页面（个税资料要去薪酬标准、工资表要去个税资料）在 `connect_shell` 里登记（`:94-110`）。
- 全局搜索框照旧只搜员工档案（`crates/hr-ui/src/shell.rs:373-386`），二期不动。
- WP20 先建四个空壳页面（中间一句"这一页还在施工中。"，用 `widgets::empty_state`），由后面的包逐个替换；WP41 验收时 `grep -rn "施工中" crates/` 必须没有输出（总纲 WP20）。

二级菜单的文字色、选中样式、悬停行为全由 `render_page_item`（`crates/hr-ui/src/shell.rs:507-525`）统一处理，不要为这四个页面另写样式（侧栏悬停和选中共用一组颜色的坑，`AGENTS.md` 第 10 节）。

### 1.2 导航的测试

- `crates/hr-ui/tests/shell.rs`："六个一级组都在"（`:283-309`）和"组织与岗位排第 2 位"（`:314-345`）两条断言照旧成立（总纲 2.8）。新增一条：进到"工资"组后二级里有"工资表、薪酬标准、个税资料、工资规则"四项（按名称在 `find_all_by_role(Role::TreeItem)` 里找，`:103-120` 的 `nav_item` / `click_nav_item`），点"工资规则"后面包屑可点的"工资"回到 `Page::Payroll`，`Page::home("工资") == Some(Page::Payroll)`；"社保"仍是灰的、带"第 2 期"。
- `crates/hr-ui/tests/a11y_ids.rs`（归 WP20，**只加四个页面**）：页面清单（`:41-57`）加 `Page::Payroll`、`Page::SalaryStandards`、`Page::TaxData`、`Page::PayRules`。对话框的无障碍叠画测试**不写在这个文件里**——各对话框写在做那个对话框的包自己的 `tests/pay_*_ui.rs` 里（总纲 4.2，修订版），分工在 6.1。

## 二、每个页面的版面

四个页面都是"`页面名.rs` + `页面名/view.rs`"（总纲 2.1），页面实体是 `PayrollPage`、`SalaryStandardsPage`、`TaxDataPage`、`PayRulesPage`，数据一律从 `hr_app::pay::view::…` 的展示结构取（总纲 3.6）。页面切换时数据可能已被别的页面改过：四个页面都像一期一样订阅 `DataHub`（`crates/hr-ui/src/pages/parameters/mod.rs:143-144` 的 `observe_in`），收到通知就重新取数。

### 2.1 工资表（WP21、WP23～WP26、WP38）

#### 2.1.1 版面

1366 × 768 下的样子（估算：标题栏 34 + 面包屑栏 52 + 状态栏约 28，页面内边距 20，见 `crates/hr-ui/src/metrics.rs:24` 和 `crates/hr-ui/src/shell.rs:817-864`）：

```text
┌ 标题栏 ───────────────────────────────────────────────────────────────────────────┐
│ 面包屑 工资 / 工资表             [搜索姓名或工号  Ctrl K]   到期提醒   操作人：某 │
├───────────────────────────────────────────────────────────────────────────────────┤
│ 2027 年 1 月工资表  〔编辑中〕                      ← 页头（大标题 + 状态标签）   │
│ 计划 2027-02-05 发放 · 税款所属期 2027-02 · 共 34 人 · 上次计算 01-28 16:20       │
│ 应发合计 … · 代扣合计 … · 实发合计 …            ← 三项合计（2026-12-25 从标题行挪来）│
│                                                                                   │
│ ┌───────────────────────────────────────────────────────────────────────────────┐ │
│ │ 工资表            [计算] [税额核对…] [封账…] [导出 Excel…] [工资条…] [作废这个月份…] │ │
│ │                                                                               │ │
│ │ 月份 [2027-01 ▦] [◂][▸]   部门 [全部 ▾]   ☐ 只看有提醒的行          [选择列…] │ │
│ │                                    [名单…] [一次性发放…] [粘贴] [从文件导入…] │ │
│ │ ⚠ 横幅（只在有事时出现，见 2.1.3）                                            │ │
│ │ ┌────┬────┬──────┬────────┬───────────────────────────────────────────┬────┐  │ │
│ │ │工号│姓名│部门  │本月计发│ 年度薪酬 │ 固定工资 │ …（横向滚动）       │备注│  │ │
│ │ ├────┼────┼──────┼────────┼───────────────────────────────────────────┼────┤  │ │
│ │ │(固定四列，不随横向滚动) │ 白底 = 可编辑   浅灰底 = 算出来的         │    │  │ │
│ │ ├────┴────┴──────┴────────┴───────────────────────────────────────────┴────┤  │ │
│ │ │ 合计（计发 32 人）      │ 180,000.00 │ 60,000.00 │ … │ … │ 98,765.43│    │  │ │
│ │ └────┴────┴──────┴────────┴───────────────────────────────────────────┴────┘  │ │
│ │ 双击白底的格修改 · Tab / Enter 跳格 · Ctrl+V 从 Excel 粘贴      [撤销] [重做] │ │
│ └───────────────────────────────────────────────────────────────────────────────┘ │
└ 状态栏：共 34 人 · 在职 28 人 · 上次备份 …              数据文件：…   v0.1.0 ─────┘
```

- 页头：`widgets::page_header`，标题 `"2027 年 1 月工资表"`（编号 `payroll-title`）后面跟状态标签（编号 `payroll-status`）：编辑中 = 中性柔和标签；已封账 = 中性柔和标签加锁图标 `IconName::Lock`；误建作废 = 危险柔和标签"已作废"。说明行（编号 `payroll-subtitle`）：
  - 编辑中："计划 2027-02-05 发放 · 税款所属期 2027-02 · 共 34 人 · 上次计算 01-28 16:20"（没算过时写"还没有计算过"）。算过的月份（编辑中、已封账都是）后面接三项合计"应发合计 ×× · 代扣合计 ×× · 实发合计 ××"：单独一个元素（编号 `payroll-summary`，文字比说明深一点），窗口窄时整句折到下一行、不在数中间断开。**2026-12-25 从卡片的标题行挪到这里**：标题行的按钮并成一行后那里放不下它（见下面"标题行"）。
  - 已封账："已于 2027-01-30 由某人封账，更正请在之后的月份做补发或补扣 · 计划 2027-02-05 发放"（实际发放日期和计划的不一样时加"· 实际 2027-02-06 发放"）。这句是总纲 WP21 定的。
  - 已作废："这个月份已作废，只作标记、不删除 · 原因：建重复了 · 某某于 01-29 作废。"原因、时间、操作人取 `PayPeriodView.void_reason` / `voided_at` / `voided_by`（修订版加的三个字段，总纲 3.6；8.1 第 10 条已裁定）；三个都是空时退回只写"这个月份已作废（误建），只作标记、不删除。"
- 卡片：一张卡片撑满页头以下的高度（`widgets::card(cx).flex_1().min_h_0()`），从上到下是标题行、工具行、横幅、表格、合计行、底部说明行。

**标题行**（`widgets::card_header_actions`）：左边只有标题"工资表"（三项合计在页头的说明行里，2026-12-25 挪过去的）；右边的按钮按每月的先后排成**一行**：

| 编号 | 文字 | 样式 | 什么时候能点 |
|---|---|---|---|
| `payroll-calculate` | 计算 | 结果不是最新的（`needs_recalc`）时是主按钮，否则次要；后台计算中禁用并画 `Spinner` | 编辑中 |
| `payroll-tax-check` | 税额核对… | 次要；有没处理的差异时文字用警示色（见 2.1.3） | 编辑中（已封账的月份改叫"查看税额核对"，只读） |
| `payroll-close` | 封账… | `quiet_danger_button`（打开不可逆操作的按钮：平时中性、停上去变红，`AGENTS.md` 第 11 节；实心红留给对话框里的确认键） | 编辑中 |
| `payroll-export` | 导出 Excel… | 次要 | 编辑中、已封账 |
| `payroll-payslip` | 工资条… | 次要（WP38 加） | 编辑中、已封账 |
| `payroll-void` | 作废这个月份… | `quiet_danger_button`；放在按钮组最右边，和前面的隔开 | 编辑中（对话框见 5.12） |

已封账的月份，标题行右边只留：`payroll-export`、`payroll-payslip`、`payroll-correct-date`（更正实际发放日期…，次要）、`payroll-replay`（复算核对…，次要，后台跑时禁用并画 `Spinner`）、`payroll-tax-check`（只读查看）。已作废的月份一个按钮都不放（七、11）。

编辑中的月份六个按钮（看的是最后一个月时七个）**排成一行**放在标题行右边（`h_flex().items_center().gap_2()`）：计算、税额核对、封账、（看的是最后一个月时）新建下个月、导出 Excel、工资条，隔 8px 后是作废这个月份。2026-12-25 之前是分两行的（第一行计算、税额核对、封账，第二行新建下个月、导出、作废；三项合计在标题行左边），A 线合并后两条常态横幅加上两行按钮，1366 × 768 下表格只露出三行数据，所以并成一行、三项合计挪到页头的说明行：按钮连同"工资表"三个字约 710px，卡片内宽约 1062px，最小窗口（1024 × 640，卡片约 740px）也放得下。

**工具行**（`h_flex().items_end().flex_wrap().gap_3()`，放不下时整组换行，同一期筛选条 `crates/hr-ui/src/pages/employees.rs:731-769`）：左边是筛选项（每个用 `widgets::field` 包：说明在上、控件在下）：

| 编号 | 说明 | 控件 | 说明 |
|---|---|---|---|
| `payroll-month` | 月份 | 年月栏 `support::month_field` 那套控件（`MonthFieldState`，可以直接输 `2027-01`，也可以点按钮选） | 切到别的月份就显示那个月；切过去的月份还没建时显示空状态（见下面）。打开页面时默认停在最新的一个没作废的月份（都作废了就停在最新的那个）；"上个月 / 下个月"按 `pay_periods()` 里有的月份跳，不按日历 |
| `payroll-prev-month` / `payroll-next-month` | （无说明，贴在月份栏右边） | 两个图标按钮 `metrics::inline_button`，图标 `ChevronLeft` / `ChevronRight`，提示文字"上个月""下个月" | 切到已存在的上一个 / 下一个月份；没有就禁用 |
| `payroll-department` | 部门 | `Select`（宽 148px，同一期）：全部 + 各部门名称 | 只影响表格显示哪些行，不改名单 |
| `payroll-only-flagged` | （勾选框，带文字） | `Checkbox::new(..).label("只看有提醒的行")` | 勾上后只显示带提醒的人：算不出来的（`PayrollView.problems` 里有他）、`PayrollView.warnings` 里有他的（实发为负、同一月两段在职）、税额核对里还有没处理差异的（`tax_check` 的 `unresolved` 行；这一份数页面为了画横幅本来就要取）。勾上后一行为不剩时表格里写"没有带提醒的行。" |
| `payroll-columns` | （按钮） | `standard_button("选择列…")` | 打开选列对话框（2.1.5） |

右边是编辑和名单类的操作：

| 编号 | 文字 | 说明 |
|---|---|---|
| `payroll-members` | 名单… | 打开"名单与核对"对话框（2.1.6）：看名单和在职名册的差异、重新取名单、手工加入人员、把手工加入的人移出名单 |
| `payroll-adjust` | 一次性发放… | 打开"一次性发放与补差"对话框（5.3） |
| `payroll-paste` | 粘贴 | 读剪贴板里 Excel 复制的一块，从选中的格起铺开，先弹预览（5.9）；和 Ctrl+V 等价，给不记得快捷键的人 |
| `payroll-import` | 从文件导入… | 选一个现行表格式的文件，只取手工列，预览后写入（5.10） |

编辑中的月份才画这四个按钮。工具行右边的四个按钮加左边的筛选项，在 1366 宽下按真实字宽估算约 980px（卡片内宽约 1062px），应当放得下；**这一行放不放得下只能靠截图确认**（`AGENTS.md` 第 10 节），放不下时靠 `flex_wrap` 换到第二行，不多占一整行的高度去硬塞（示意图里画的就是换行后的样子，那是最占高度的情况，表格能剩几行按它估）。

#### 2.1.2 表格

表格的组件组合：自己的表格委托 + `table_fit::host` + `DataTable`，同一期员工列表（`crates/hr-ui/src/pages/employees.rs:175-267`、`:770-778`）。和一期不同的设置：

- `TableState::new(..).cell_selectable(true).row_selectable(false).col_selectable(false).row_header(false).sortable(false)`。开单元格选择才有 `SelectCell` / `DoubleClickedCell` 事件（`组件库 src/table/state.rs:98-111`）；关掉行选择是因为组件库在"行首列隐藏时，再次单击已选中的格会把选择升级成整行"（`:1284-1293`，要 `row_selectable` 为真才会发生），工资表不需要选整行；`row_header(false)` 关掉组件库在单元格选择模式下自动加的行首列（`:352-353`、`:658-661`）。
- `Column::selectable(false)` 给所有只读列（含"本月计发"那一列）：组件库的左右方向键跳格会自动跳过不可选的列（`组件库 src/table/state.rs:1326-1329`），双击只读列也不会发出 `DoubleClickedCell`（`:1266-1275`）。这样"跳过只读列"一大半是组件库现成的行为，项目自己只需补 Tab / Enter。
- 前四列 `Column::fixed_left()`（`组件库 src/table/column.rs:171-174`；左固定的列必须排在最前，`:32`）。`DataTable::new(..).bordered(false).with_size(ROW_HEIGHT).header_row_height(HEADER_ROW_HEIGHT)`，斑马纹照旧关掉、在委托的 `render_tr` 里用 `grid::zebra_row`（`crates/hr-ui/src/grid.rs:294-298`）。
- 列来自 `PayrollView.items`（按 `sort_order`，只列 `status = active` 的）：列的键是项目编码，列名是项目名称（使用者改过名，列名跟着变，总纲 WP14）。列的样子按项目的属性定，不按名字：`kind = text` 的左对齐，其余右对齐（`Column::text_right()`）；`source = manual` 的可编辑；`source` 是公式、档案、薪酬标准的只读。
- "本月计发"不是工资项目（总纲 3.7），界面在 `department` 那一列后面插一列自己的列，键固定为 `included`（不和任何项目编码重名），基准宽度 100px，`selectable(false)`。**这一格里只放开关，不放任何文字**（交叉评审第 1 轮的意见）：它是固定列，宽度有限，原因的长短由字典里的取值决定（预置的就有"入职当月缓发"六个字，使用者还能改长），文字一长就被挤成一条或者撑破 44px 的行高——一期员工列表把"已作废"标签放进 80px 的姓名列出过同样的事（`AGENTS.md` 第 10 节"标签别放进窄列"）。不计发的原因放在三个地方看：开关上的悬停提示（下面）、"名单与核对"对话框（2.1.6）、封账确认框（5.6）。

列、基准宽度和样子（基准宽度 = 最窄宽度，各列加起来约 3250px，远宽于卡片，所以这张表始终横向滚动；窗口变宽、或使用者隐藏了很多列之后各列之和小于表格宽度时，多出来的宽度按基准宽度的比例分给各列，规则在 `crates/hr-ui/src/table_fit.rs:136-170`）：

| # | 键（项目编码） | 预置列名 | 基准宽度 | 对齐 | 页面上 | 固定 |
|---|---|---|---|---|---|---|
| 1 | `employee_no` | 工号 | 92 | 左，等宽字体 | 只读 | 左 |
| 2 | `name` | 姓名 | 80 | 左 | 只读；算不出来的人这一格名字后面带红色叉号（停上去是 `PayProblemView.message`），带提醒的人带橙色小三角（`IconName::TriangleAlert`，`xsmall()`；停上去是 `PayWarningView.message`）。只放小图标，不放文字标签——列只有 80px（`AGENTS.md` 第 10 节"标签别放进窄列"） | 左 |
| 3 | `department` | 部门名称 | 110 | 左 | 只读 | 左 |
| 4 | `included`（不是项目） | 本月计发 | 100 | 左 | 只有一个开关（`Switch`，编号 `("pay-included", 行号)`），别的不画。开关的悬停提示（`tooltip`）：开着时"本月计发。点一下关掉，要选原因"；关掉时"本月不计发：借调。点一下恢复计发"（冒号后面是 `PayLineView.off_reason`，服务层翻好的原因名称；填过补充说明时再接一句 `off_note`——总纲 3.6，8.1 第 26 条已裁定） | 左 |
| 5 | `id_number` | 身份证号 | 190 | 左 | 只读，默认掩码（`PayrollView.lines[].id_number_masked`） | |
| 6 | `annual_salary` | 年度薪酬 | 120 | 右 | 只读（要改去"薪酬标准"） | |
| 7 | `fixed_wage` | 固定工资 | 120 | 右 | 只读，浅灰底 | |
| 8 | `advance_performance` | 预发绩效 | 120 | 右 | 只读，浅灰底 | |
| 9 | `fixed_amount` | 固定发放额 | 120 | 右 | 只读，浅灰底（在岗的人这一格是空的） | |
| 10 | `attendance_deduction` | 考勤扣款 | 120 | 右 | **可编辑**，白底 | |
| 11 | `village_allowance` | 驻村补贴 | 120 | 右 | **可编辑**，白底 | |
| 12 | `gross_pay` | 应发工资 | 120 | 右 | 只读，浅灰底，半粗 | |
| 13 | `social_pension` | 代扣养老 | 120 | 右 | **可编辑** | |
| 14 | `social_pension_other` | 代扣其他单位养老 | 140 | 右 | **可编辑** | |
| 15 | `social_unemployment` | 代扣失业 | 120 | 右 | **可编辑** | |
| 16 | `social_unemployment_other` | 代扣其他单位失业 | 140 | 右 | **可编辑** | |
| 17 | `social_medical` | 代扣医疗基本险 | 140 | 右 | **可编辑** | |
| 18 | `social_critical_illness` | 大病医疗（固定金额） | 168 | 右 | **可编辑** | |
| 19 | `social_hpf` | 代缴公积金 | 120 | 右 | **可编辑**；保存后按这一项的取整方式取整，预览里这一格带"已取整"的记号（`PreviewCell.rounded`），汇总行报"被取整 N 格"（8.1 第 16 条已裁定） | |
| 20 | `social_total` | 代扣代缴社保公积金合计 | 180 | 右 | 只读，浅灰底，半粗 | |
| 21 | `income_tax` | 代扣个人所得税 | 130 | 右 | 只读，浅灰底；按扣缴端的数改过的格右上角有铅笔记号 | |
| 22 | `deduction_total` | 扣款合计 | 120 | 右 | 只读，浅灰底，半粗 | |
| 23 | `after_tax` | 税后工资 | 120 | 右 | 只读，浅灰底，半粗 | |
| 24 | `union_fee` | 代扣工会经费 | 130 | 右 | 只读，浅灰底 | |
| 25 | `net_pay` | 实发工资 | 130 | 右 | 只读，浅灰底，半粗；小于 0 的红字；本月有一次性发放或补差时有 `HandCoins` 小记号 | |
| 26 | `remark` | 备注 | 200 | 左 | **可编辑**（文字） | |

列名是数据：基准宽度里已经给最长的预置列名留了位置（"代扣代缴社保公积金合计"11 个字约 154px 加内边距）；使用者后来加的项目、改长的名称，按"列名字数 × 14 + 32"和"数字列至少 110"里大的那个取（规则写进委托，不逐列写死）。这些数是估算，截图后调。

单元格的画法（委托的 `render_td`）：

- 数字：`format_cents`；`None` 显示次要色的"—"。颜色只有三种来源：只读的公式列、档案列铺 `cx.theme().muted`（组件库主题里的"浅灰底"，默认浅色主题是 `muted.background`，`gpui-component-1.0.0/src/theme/default-theme.json` 的 Default Light 段；四套主题里的实际效果**未核实**，截图看）；负数用 `cx.theme().danger`；不计发的人整行文字用 `theme.muted_foreground`。
- 浅灰底铺在格子上会盖住组件库的悬停、选中底色（组件库是在行上后铺的，`crates/hr-ui/src/grid.rs:291-293` 的注释）：如果截图里公式列看不出悬停，改成只在表头铺色（委托的 `th_bg`，`组件库 src/table/delegate.rs:118-120`）加正文的文字色区分——留给施工时看截图定（七、1）。
- `overrides` 里有这一项的编码（按扣缴端的数改过 R）：格子右上角画 `IconName::Pencil`（`xsmall()`，次要色），停上去写"已按扣缴端的数改成 ××.××（系统数 ××.××）；到「税额核对」里可以恢复系统数"。
- 实发小于 0：这一格文字用警示红、半粗，停上去写处理办法："实发为负：扣款超过了应发。处理办法二选一——把负数记成一笔欠扣，在下个月做不计税的补扣；或者点上面的「去处理」写明怎么处理的。"（二期方案 5.6；默认口径问题 13）
- `adjustment_net` 里这个人的净额不为 0：实发那一格画 `IconName::HandCoins`（`xsmall()`），停上去写"本月另有一次性发放 / 补差，净额 ××.××，已计入实发"。
- 读屏：委托实现 `cell_label`（`组件库 src/table/delegate.rs:173-175`），返回这一格显示的文字，读屏软件才读得出内容。

**合计行**画在表格下面单独一行（总纲 WP0 的结论：组件库的 `frozen_rows` 只冻结最前面的若干行，钉不住最后一行，`组件库 src/table/state.rs:663-703`），编号 `payroll-totals`：左边"合计（计发 N 人）"，右边各列的合计（`PayrollView.totals`，只加计发的人）。它和横向滚动的对齐是 WP0 要顺手验证的事（4.2 第 7 项）：对不齐就改成"合计作为表格的最后一行"，结论写进 `grid-spike.md`。

**底部说明行**（`h_flex().justify_between()`，同一条细线隔开）：左边平时是操作提示（编号 `payroll-hint`）："双击白底的格修改 · Tab / Enter 跳到下一格 · Ctrl+V 从 Excel 粘贴（先预览） · Ctrl+Z 撤销"，键名用 `Kbd::label(..).appearance(true)` 画成键帽；正在编辑的格有问题时，这一行换成出错说明（编号 `payroll-cell-problem`，样子同 `widgets::problem_line`）："考勤扣款（某，工号）：不是金额，请写成 1234.56 这样的数字"——项目名、人、原因都取 `PreviewCell` 的 `item_label`、`name`、`problem`（修订版加的，服务层翻好的），界面只拼括号和冒号（服务分册 4.2 节列全了：不是金额、扣款项请填正数、是按公式算的不能直接修改、本月不计发的人不能编辑、不在本月的名单里），界面不自己编原因。右边是"显示 N 人 · 不计发 M 人"和两个文字按钮 `payroll-undo`（撤销，图标 `Undo2`）、`payroll-redo`（重做，图标 `Redo2`），撤销 / 重做栈空的时候禁用。

已封账或已作废的月份：表格只读——`cell_selectable(false)`，双击没有任何反应，不出现编辑框，横幅和编辑类按钮都不画。

#### 2.1.3 横幅

放在工具行下面、表格上面，每条是"`div().id(..).test_support()` 套一个 `Alert`"，都在 `flex_shrink_0` 的容器里，表格拿剩下的高度。同时可能出现好几条，最满的时候表格只剩三四行——这是异常状态，截图标出"所有横幅同时出现"的样子看一眼（6.5）。

| 编号 | 什么时候出现 | 样式 | 文字 | 按钮 |
|---|---|---|---|---|
| `payroll-banner-recalc` | `needs_recalc` | 警告 | "薪酬标准、扣除记录或参数改过了，表里的结果不是最新的。点「计算」重算。" | 无（算过就消失；不可关） |
| `payroll-banner-problems` | `problems` 不为空 | 错误 | "有 N 人算不出来（如没有现行有效的薪酬标准），金额是空的。到「薪酬标准」补上，或到「名单…」重新取名单，再点「计算」。"（2026-12-25 压短的：原来的两句在 1366 × 768 下折成两行；各人的具体原因在姓名那一格的红色叉号上，这里只说有几个人、去哪里改） | 无；勾上"只看有提醒的行"逐个看（各人的原因在姓名那一格的红色叉号上） |
| `payroll-banner-negative` | `warnings` 里 `kind` 是实发为负（`WarningKind::NegativeNet`）、并且 `negative_note` 为空的行——正是服务层封账时拦的那一种（服务分册 4.8 节第 7 条） | 警告 | "有 N 行实发为负还没写处理说明，处理之前不能封账。" | "去处理"（编号 `payroll-negative-open`，打开 5.4 的对话框） |
| `payroll-banner-tax-check` | 编辑中一直显示 | 本月后面还有同一期的月份：提示；否则未录入扣缴端数：提示；有差异：警告；一致：成功 | 本月**不是**它的税款所属期的最后一笔（`PayrollView.shared_tax_periods` 里有比本月晚的月份）："扣缴端的税额录在后一笔 ×× 月上，本月不用录。"（×× 是同一期里晚于本月的月份，由早到晚列出；这种月份本来就不录税额，不能一直挂着"还没有录入"——交叉评审第 2 轮的意见）/ "还没有录入扣缴端算出的税额。" / "税额核对：还有 N 处差异没处理。" / "税额核对一致（N 人）。" | "去核对"（编号 `payroll-tax-check-open`，打开 5.5 的对话框） |
| `payroll-banner-shared-period` | `shared_tax_periods` 不为空 | 提示 | "税款所属期 2027-02 里还有别的编辑中的月份（2026-12）：这几份工资表合并计税，减除费用只计一次；"后半句看排位：后面还有同期的月份时，"扣缴端的数录在后一笔上"只写在上一条横幅里（两条同时出现时不重复）；没有时接"本月是这一期的最后一笔，扣缴端的税额录在本月上。"（二期方案 5.4） | 无 |

横幅里放按钮的做法照外壳的到期提醒横幅（`crates/hr-ui/src/shell.rs:695-748`、`:751-757`）：按钮层绝对定位叠在提示条右端，提示条自己给右边留出内边距。这些横幅都不带组件库的关闭按钮，不会出现 `close` 重名。

还有两种情况不单列一行：**同一月两段在职**（`WarningKind::SplitEmployment`）只在姓名那一格画橙色小三角、停上去看说明，不占横幅；**点「计算」报出全月性的错**（还没设置某个参数，服务层的 `calculate_payroll` 这时什么都不写）时，在横幅的位置放一条错误样式的 `payroll-banner-calc-error`，文字是服务层给的（"还没有设置「××」，请到工资规则里填入并核对"），带按钮 `payroll-go-rules`（"去工资规则"，经 `Navigator` 切页面）。参数没填全的时候改手工项照样保存得下，只是公式格不写（服务分册 3.5 节"算不出来怎么办"）——这时 `needs_recalc` 为真，`payroll-banner-recalc` 照常提示，不打断录入。

#### 2.1.4 编辑（WP22、WP23）

三种入口最后都走 `set_entries(month, changes, source)`（总纲 3.6、3.7）：第三个参数是改动的来源 `EntrySource::{Single, Pasted, Imported}`，服务层只拿它记日志（"来自单格 / 粘贴 / 导入"），界面在三个入口分别传对应的值（修订版加的参数，总纲 8.4 第 17 条已裁定）。

1. **改一格**：双击可编辑的格 → 表格发出 `DoubleClickedCell(行, 列)` → 这一格画成输入框（编号 `ElementId::from(format!("pay-cell-{行}-{列}"))`），光标在框里、内容是原来的值 → 回车或 Tab 确认 → `preview_entries` 校验这一格 → 没问题就 `set_entries(.., EntrySource::Single)`，按返回的 `PayrollView` 重画；有问题就留在编辑状态，格子描红、原因写在底部说明行（2.1.2），不弹窗。Esc 取消这一格的修改。
2. **从 Excel 粘贴**：表格有焦点时按 Ctrl+V，或点"粘贴"按钮 → 读剪贴板文本，按制表符和换行切开，从选中的格起向右下铺开，只落进可编辑的列（越界的、只读的格丢弃）→ `preview_entries` → **先弹预览**（5.9）→ 确认后才 `set_entries(.., EntrySource::Pasted)`。
3. **按模板导入**："从文件导入…" → `support::pick_files(false)` → `preview_sheet_import` → 同一个预览对话框（5.10）→ 确认后把预览里的 `changes` 原样交给 `set_entries(.., EntrySource::Imported)`。

跳格：Tab 到右边下一个可编辑的格（跳过只读列；到行尾就到下一行第一个可编辑的格；最后一行最后一格之后结束编辑），Shift+Tab 反向，Enter 到下一行同一列。未编辑时左右方向键在可编辑的格之间移动（组件库自带，`组件库 src/table/data_table.rs:23-24`）、上下方向键换行（`:21-22`）；跳到被横向滚动遮住的列时组件库会把它滚进视野（`select_cell(.., scroll = true)` 调 `scroll_to_col`，`组件库 src/table/state.rs:935-943`），而且只在不看得见的时候才滚（`scroll_to_item` 是非严格的，`引擎 src/elements/uniform_list.rs:150-157`）。

撤销 / 重做是界面自己的事（总纲 3.7）：页面记下每一批确认过的改动和这些格原来的值；撤销就是再提交一批"改回原值"的 `changes`（同样经过 `set_entries`，有校验和日志）。一批 = 一次单格确认，或一次整块粘贴。被校验拦下、没有写入的那一批不进栈。编辑中按 Ctrl+Z 是输入框自己的撤销（组件库输入框的按键上下文更深，先接住），不动页面的栈。

没有"草稿"：每一次确认都立刻写库。所以"有没保存的修改"只可能是**正在编辑、文字还没确认的那一格**。这时切月份、点别的页面：内容合法就先确认再走；内容有问题就拦住，弹一条提醒通知"这一格的内容还没保存（有问题）：改正它，或按 Esc 放弃"，不弹对话框。

怎么组合组件库的组件、以及"就地编辑"和"弹出小表格窗口"两种做法的比较，见第三章。

#### 2.1.5 选列对话框

26 列在 1366 宽下放不下，靠固定列、横向滚动和列的显示隐藏（二期方案 7.2）。对话框照一期名册页的选列对话框另写一个（`crates/hr-ui/src/pages/roster/columns_form.rs:22-226` 的做法：三列的格子、每项一个勾选框加"往前挪 / 往后挪"箭头、顶上"全选 / 全不选"）：一期的 `ColumnsForm` 是 `roster` 模块私有的（`crates/hr-ui/src/pages/roster.rs:30`）、按 `RosterColumn` 定型，而且那个文件不在总纲 4.2 的归属表里，所以不改它，在 `pay/payroll/dialogs.rs` 里照着写一个按（键、列名）的 `PayColumnsForm`。元素编号沿用它的规则（`columns-form`、`columns-list`、`column-visible-{键}`、`column-up-{键}`、`column-down-{键}`、`columns-show-all`、`columns-hide-all`），确认按钮 `payroll-columns-save`（"确定"）。

- 工号、姓名、部门名称、本月计发四列不能取消（灰掉、提示"固定列总是显示"）；顺序不在这张表里调（固定列必须在最前，`组件库 src/table/column.rs:32`）。
- 勾上的列和先后记进界面设置 `ui.payroll.columns`（JSON：项目编码的清单），随备份保存、不记日志，写法同一期详情分栏的宽度（`crates/hr-ui/src/pages/employees.rs:306-307`、`:675-688`，服务层的 `setting` / `set_setting` 在 `crates/hr-app/src/system.rs:141`、`:146`）。使用者后来停用的项目不在清单里。
- 默认全部显示。拖动列边界调宽照旧由组件库处理，`table_fit` 让拖过的宽度保持（`crates/hr-ui/src/table_fit.rs:197-212`）。

#### 2.1.6 "名单与核对"对话框

工资月份的名单在新建时生成，之后档案有变动不会自动改（总纲 3.6 取名单的规矩）。对话框宽 860px，自己拼（`window.open_dialog` 加 `DialogFooter`，写法同 `support::notice_dialog`，`crates/hr-ui/src/support.rs:323-349`；不用 `form_dialog`，因为它底部必有一个确认键，而这个对话框只要"关闭"），内容是一个视图 `MembersForm`。内容：

- 说明一行："这个月的名单在新建时取自员工档案。档案有变动（新入职、离职、办内退）要点「重新取名单」，已关掉的计发开关会保留；已封账的月份不能重取。手工加入的人重新取名单也不会被移出；要停发可以关掉他的计发开关，或者选中他点「移出名单」（要填原因）。"（"移出名单"是修订版加的用例 `remove_member`，总纲 3.6；8.1 第 20 条已裁定）
- 差异表（`grid::new_table`，编号 `members-diff`，可选行）：数据是 `member_diff(月份)` 的 `MemberDiff`（服务分册 3.6 节定下了字段），三组行按下面的顺序排进同一张表，用"哪一类"一列的柔和标签区分（组件库的表格有没有正文里的分组标题行**没有核实**，所以不靠它）。列：工号、姓名、档案状态（`DiffRow.status`）、哪一类、原因（`explanation`，服务层翻译好的文字，界面原样显示）：

| 顺序 | 哪一类 | 来源 | 原因一栏是什么 | 样子 |
|---|---|---|---|---|
| 1 | 名册里有、没计发 | `in_roster_not_paid` | 不计发原因的名称，或"当月不在职（入职日期 ×× 或 离职日期 ××）" | 中性标签 |
| 2 | 计发了、不在名册里 | `paid_not_in_roster` | "内退（固定月金额）""当月离职""手工加入" | 中性标签 |
| 3 | 对不上 | `unexplained` | `explanation` 原样显示 | 警示色标签，整行文字用警示色 |

第 3 组说明档案的状态或日期有问题（比如状态是"离职"却没有离职日期），只是提醒、不拦任何操作（服务分册 4.1 节）。某一组一行都没有时，表上面的一句汇总（`members-diff-summary`）照实写"名册里有、没计发：N 人 · 计发了、不在名册里：N 人 · 对不上：N 人"。
- 按钮（标题行右侧，规范"新增在右上"）：`members-refresh`（"重新取名单"，次要；点了直接做、不弹确认——它改的是这个月的名单，但随时可以再取，不算不可逆；已封账的月份禁用）、`members-add`（"加入人员…"，打开一个嵌套的小对话框）、`members-remove`（"移出名单…"，`quiet_danger_button`，要选中下面"手工加入的人"小表里的一行，见下）。
- 重新取名单的结果（编号 `members-refresh-result`，`DescriptionList`；只有做过一次之后才出现）：照 `MemberRefresh` 逐项列——新增 N 人、移出 N 人、重新进入 N 人、保留的已关掉的计发开关 N 个、名单口径或部门跟着变的 N 行（`kept_off`、`deactivated`）；前三项各跟一句名字（最多列 5 个，多的写"等 N 人"）。全是 0 时写"名单没有变化。"同时弹通知"重新取名单：新增 N 人、移出 N 人，已关掉的开关保留"。
- 加入人员（嵌套对话框 `members-add-form`，宽 560）：一个可搜索的下拉 `members-add-person`（"输入姓名或工号查找"，选项是档案里不在本月名单里的人；一期做法 `crates/hr-ui/src/pages/status_change.rs:65`、`:103-108`）、说明"手工加入的人记进操作日志；以后重新取名单也不会把他移出。"确认键 `members-add-confirm`（"加入"）。服务层拒绝时的文字原样显示在下拉框下面（`members-add-person-problem`）：已经在名单里（"某已经在 2027-01 的名单里"）、按状态不进工资表又没有薪酬标准（"这个人按状态不进工资表，也没有现行有效的薪酬标准；确实要发请先到薪酬标准里登记"，这时下面多一个文字按钮 `members-add-go-standards`"去薪酬标准"）。加入后差异表重取、弹通知"已把某某加入 2027 年 1 月的名单"。
- **手工加入的人**（小表 `members-manual`，差异表下面，标题"手工加入的人（N）"；`grid::new_table`，可选行）：数据是 `PayrollView.lines` 里 `joined_by == JoinSource::Manual` 的行（`PayLineView.joined_by` 是总纲 3.6 第 2 轮修订加的字段：`rule` 按规则带出 / `manual` 手工加入；总纲 WP21 要求按它判断）。列：工号、姓名、部门、本月计发（"计发" / "不计发：借调"）。一行都没有时这一块只写一句"这个月没有手工加入的人。"，下面的"移出名单"是灰的。
- **移出名单**（`members-remove`，`quiet_danger_button`，**只对这张小表里选中的行开放**；没选中时禁用，已封账的月份禁用）：点下去先过 `ReasonForm::new` 加红色确认（`members-remove-confirm`，"确认移出"）。影响范围第一条是警示："移出后某某不在 ×××× 年 × 月的名单里，这个月不计算、不导出。"其余："不改档案里的状态；以后要发再用「加入人员」加回来。"、"之后的「重新取名单」不会把他带回来（规则里以后有了他才会重新激活）。"、"他这个月已经录了的手工项留着不删（红线 2）。"、"这次移出（含原因）会记进操作日志。"（日志是 `void` / `pay_member`："哪个月、把手工加入的谁移出名单；原因"，总纲 3.6。）确认后调 `remove_member(月份, 人, 原因)`（只对手工加入的行：置 `active = 0`、不删除），工资表、差异表和小表重取，弹通知"已把某某移出 2027 年 1 月的名单"。服务层拒绝时文字原样显示在按钮下面（`members-remove-problem`），例如原因空着（"移出名单要填写原因，原因会记进操作日志"，服务分册 4.1 节）；"这一行是按规则进名单的"那一种不会出现——小表只列手工加入的人。

#### 2.1.7 空状态和异常

| 情况 | 页面上是什么 |
|---|---|
| 一个月都没建 | 页头只有"工资表"三个字，说明行"每月工资在这里计算、核对、封账和导出。"；卡片中间是空状态（编号 `payroll-empty`）：`widgets::empty_state(IconName::Wallet, "本月还没有工资表。", "点下面的按钮新建：系统会按员工档案取名单，之后填手工项、计算。", 引导按钮)`，引导按钮 `payroll-create`（主按钮，文字"新建 2027 年 1 月工资表"，月份是 `next_period_defaults().month`——一个月都没有时是"今天"所在的月，总纲 3.6） |
| 切到一个还没建的月份 | 同样的空状态，按钮文字照预填的月份写（"新建 2027 年 2 月工资表"——是 `next_period_defaults().month`——最后一个月份（含已作废的）加一个月，总纲 3.6 第 2 轮修订；从更晚的月份过来点的，建的也是它，对话框里写得明白）；这个月份早于最后一个已有月份（中间空着的）时按钮不画，改成一句"不能补建过去的月份（最后一个是 2027-01）。"（总纲 3.6 `create_period`） |
| 月份有、名单是空的 | 表格画委托的 `render_empty`（`组件库 src/table/delegate.rs:210-221`）："这个月还没有人。点「名单…」重新取名单，或手工加入人员。" |
| 已作废的月份 | 页头写"已作废（误建）"，表格只读、显示当时存的数，标题行没有任何按钮，工具行只剩月份和上一个月 / 下一个月两个箭头（能离开这一页就行） |
| 取数失败 | 卡片顶部 `widgets::error_banner`，表格保持上一次的内容（同一期员工列表 `crates/hr-ui/src/pages/employees.rs:541-552`） |

新建工资表的入口只有两处：空状态里的引导按钮 `payroll-create`；看的是最后一个月时，标题行右边多一个 `payroll-new-month`（"新建下个月…"）。新建对话框见 5.1。

### 2.2 薪酬标准（WP27）

每人自某月起按哪一种发法、金额多少；一个人可以有多段，新的一段生效时旧的自动截止到上个月末（默认口径问题 1）。

```text
薪酬标准                                                   ← 页头
每人自某月起按哪一种发法、金额多少；一个人可以有多段，新的一段生效时旧的自动截止。

┌ 薪酬标准  共 30 人有现行标准 · 年薪制 28 · 固定月金额 2 ─────────────── [批量导入…] [新增…] ┐
│ 人员 [全部人员 ▾（可搜索）]                                                   发法 [全部 ▾] │
│ ⚠ 追溯提示（保存后出现，可关）                                                              │
│ ┌──────┬────┬──────┬────────┬──────────┬──────────┬────────┬────────┬──────────┬──────┐     │
│ │工号  │姓名│部门  │发法    │年度薪酬  │每月金额  │自      │至      │来源      │状态  │     │
│ │S0001 │某一│综合部│年薪制  │150,000.00│—         │2026-01 │2026-12 │手工登记  │历史  │     │
│ │S0001 │某一│综合部│年薪制  │180,000.00│—         │2027-01 │一直有效│手工登记  │现行  │     │
│ └──────┴────┴──────┴────────┴──────────┴──────────┴────────┴────────┴──────────┴──────┘     │
│ 选中一行后：                                                           [作废…]      [修改…] │
└─────────────────────────────────────────────────────────────────────────────────────────────┘
```

- 页头：`widgets::page_header("薪酬标准", …)`，编号 `std-title`、`std-subtitle`。
- 卡片标题行（`widgets::card_header_actions`）：标题"薪酬标准"，汇总"共 N 人有现行标准 · 年薪制 A 人 · 固定月金额 B 人"（编号 `std-summary`）；右上 `std-import`（"批量导入…"，次要，打开 2.5 的向导）、`std-add`（"新增…"，主按钮，打开 2.2.1 的对话框）。
- 筛选行：`std-person`（"人员"：可搜索的下拉，第一项"全部人员"，其余按"姓名（工号）· 部门"列出，宽 400px 同一期 `crates/hr-ui/src/pages/status_change.rs:35`；选了某人只列这个人的各段）、`std-method`（"发法"：全部 / 年薪制 / 固定月金额，宽 148px）。
- 表格：`grid::new_table(列, selectable = true)` 加 `grid::host`（`crates/hr-ui/src/grid.rs:261-289`），一行是一段：

| 键 | 列名 | 基准宽度 | 对齐 | 内容 |
|---|---|---|---|---|
| `employee_no` | 工号 | 92 | 左 | 等宽字体 |
| `name` | 姓名 | 80 | 左 | |
| `department` | 部门 | 110 | 左 | |
| `method` | 发法 | 110 | 左 | 年薪制 / 固定月金额 |
| `annual` | 年度薪酬 | 150 | 右 | 年薪制的段显示金额，否则"—" |
| `monthly` | 每月金额 | 150 | 右 | 固定月金额的段显示金额，否则"—" |
| `effective_from` | 自 | 100 | 右 | 生效月份 `2027-01` |
| `effective_to` | 至 | 110 | 右 | 截止月份；空显示"一直有效" |
| `source` | 来源 | 150 | 左 | 手工登记 / 办内退时生成 / 导入（`StandardSource` 的名称由服务层给） |
| `status` | 状态 | 90 | 左 | 柔和标签：现行（成功色）/ 历史（中性）/ 已作废（危险色） |
| `note` | 备注 | 160 | 左 | 次要色 |

  行的顺序：按人、同一个人按"自"从新到旧。已作废的段也列出来（灰掉、带标签），不作废的在前。工号、姓名、部门直接取 `SalaryStandardRow` 的三个字段（修订版加的，总纲 3.6；服务层翻好，界面不拿员工列表去对，8.1 第 9 条已裁定）。"现行 / 历史"按"今天所在的工资月份"落在段的起止里判定（`hr_domain::clock::today()` 加领域层的 `PayMonth::of`，总纲 3.2），只是显示上的分类。
- 底部操作行（表格下面一行，`h_flex().justify_end()`，同一期组织页"修改 / 停用跟着表走"）：`std-void`（"作废…"，`quiet_danger_button`，要选中一段）、`std-edit`（"修改…"，主按钮，要选中一段）；没选中时两个都禁用，提示"先在表里单击一段"。
- 追溯提示（编号 `std-banner-traceback`，可关的 `Alert::warning`）：保存后服务层返回的提示语（`save_salary_standard` 的返回值）逐条显示，不拦；返回值为空就不画。服务分册现在只返回一句"已封账月份的工资不变。"；二期方案 5.6 的另一句"按新数据重算那几个月和已发的之间的差额是 ××，可以在编辑中的月份做一笔补发或补扣"要不要顺手算出来，服务分册第八节第 15 条还没定——定了就多一句，横幅的样子不变。
- 空状态：`std-empty`——"还没有薪酬标准。点「新增…」给员工登记，或「批量导入…」一次导入。"；取数失败 `widgets::error_banner`。

#### 2.2.1 新增 / 修改薪酬标准（对话框 `std-form`，宽 720）

`support::form_dialog`，内容是一个视图实体 `StandardForm`，`Form::new().columns(2)`。

| 编号 | 说明 | 控件 | 必填 | 默认 / 说明 | 校验与出错提示 |
|---|---|---|---|---|---|
| `std-employee` | 人员 | 可搜索的下拉（选项是档案里的员工，"姓名（工号）· 部门"） | 是 | 新增时停在"请选择"；修改时只读（`Pick` 的 `locked`，`crates/hr-ui/src/support.rs:589`） | 没选："请选择人员" |
| `std-method-field` | 发法 | `Choice`：年薪制 / 固定月金额 | 是 | 年薪制 | — |
| `std-amount` | 金额（元） | 单行输入框 | 是 | 标签随发法变：年薪制是"年度薪酬（元）"，下面写"税前、含年终部分、不含单位缴费"；固定月金额是"每月金额（元）" | 不是金额："金额要填数字，例如 150000.00"；负数："金额不能是负数"（服务层 `check_segments` 也会拦） |
| `std-from` | 自（生效月份） | 年月栏 `support::month_field` | 是 | 修改时带原来的值 | 认不出："生效月份要写成 2027-01 这样的年月" |
| `std-to` | 至（截止月份，可不填） | 年月栏 | 否 | 空 = 一直有效 | 早于"自"："截止月份不能早于生效月份" |
| `std-note` | 备注 | `Textarea`（高 76px，同一期 `crates/hr-ui/src/pages/employees/form.rs:1096-1097`） | 否 | | |

- 金额框下面有一句核对说明（`hint_line`，编号 `std-amount-hint`）：年薪制时写"固定工资、预发绩效按「工资规则」里的比例由这个数按月折算"，不写具体百分比（比例是参数，界面不出现算式）。
- 新增时这个人已经有"一直有效"的一段：表单最下面多一行说明（编号 `std-cutoff-hint`，次要色）："保存后，这个人原来那一段（自 2026-01 起）自动截止到 2026-12。"月份用领域层的年月运算得出（新一段生效月份的上一个月）。总纲 WP27 要求确认里写明这一句。
- 按钮：取消（`dialog-cancel`）、确认 `std-save`（新增时"保存"，修改时"保存修改"，主按钮）。保存成功后关对话框、重新取数、弹通知"已保存 某某自 2027-01 起的薪酬标准（不写金额，同一期日志的规矩）"；服务层返回的追溯提示写进横幅并弹一条提醒通知。保存失败：`AppError::Issues` 按字段写回（`std-*-problem`），光标跳到第一个出错的字段；别的错误写在整个表单下面。
- 作废：`ReasonForm::new(影响范围, "例如：登记错了", ..)` 加 `support::form_dialog(.., ("std-void-confirm", "确认作废", true), ..)`（宽 560，同一期 `REASON_DIALOG_WIDTH`，`crates/hr-ui/src/pages/employees/actions.rs:20`）。影响范围第一条是警示："作废后这一段不再生效；作废的是现行的一段时，前一段恢复成一直有效。"其余："已封账月份的工资不变。"、"已封账月份里的段不能作废。"、"这次作废（含原因）会记进操作日志。"成功后重新取数。

#### 2.2.2 从员工档案过来

员工详情"内退"一栏（WP34，条件包）会显示"现行生活费（薪酬标准）"，旁边的"去修改…"经 `Navigator.go(Go::SalaryStandard(那个人的 EmployeeId))` 到这一页并选中那个人。变体 `Go::SalaryStandard(EmployeeId)` 由 **WP20 加好**（总纲 4.2，修订版：`Go` 定义在 `crates/hr-ui/src/support.rs:744`，处理在 `crates/hr-ui/src/shell.rs` 的 `go`，`:359-371`；把它从 WP34 挪到 WP20，因为导航归 WP20、而 WP34 是条件包——公共的跳转不该取决于问题 13 的答复）：外壳在 `go` 里切到这一页并让页面 `pick(id)`，同一期 `Go::StatusChange` 的做法（`:363-370`）。WP20 给空壳页留一个空操作的 `pick`，WP27 把它做成真的：页面带着"只列这个人"的筛选打开，`std-person` 停在那个人上，表里选中他现行的那一段。WP34 直接用，不碰 `support.rs`、`shell.rs`（总纲 WP34，修订版）。本步其余地方只需要"切到某一页"的 `Go::Page`。

### 2.3 个税资料（WP29）

```text
个税资料                                                   ← 页头
专项附加扣除和其他扣除按人、按月登记，起止月份按税款所属期填；期初累计数只在启用时用一次。

┌ 扣除记录  共 12 条 ────────────────────────────── [期初累计数…] [导入…] [新增…] ┐
│ 人员 [全部人员 ▾（可搜索）]                                                     │
│ ⚠ 保存后的提示（追溯、超过参考标准；保存后出现，可关）                          │
│ ┌──────┬────┬──────┬──────────┬──────────┬────────────┬────────────┬──────┐     │
│ │工号  │姓名│部门  │扣除项目  │每月金额  │起始（税款  │结束（税款  │状态  │     │
│ │S0002 │某乙│财务部│子女教育  │2,000.00  │所属期）    │所属期）    │现行  │     │
│ │S0003 │某丙│销售部│住房租金  │1,500.00  │2026-03     │一直有效    │现行  │     │
│ └──────┴────┴──────┴──────────┴──────────┴────────────┴────────────┴──────┘     │
│ 参考标准（录入提示，不是上限）在「工资规则 › 专项附加扣除参考标准」里维护       │
│ 选中一行后：                                               [作废…]      [修改…] │
└─────────────────────────────────────────────────────────────────────────────────┘
```

- 页头编号 `tax-title`、`tax-subtitle`。卡片标题行：标题"扣除记录"，汇总"共 N 条"（`tax-summary`）；右上 `tax-opening`（"期初累计数…"，次要，打开 2.3.2 的向导）、`tax-import`（"导入…"，次要，打开 2.3.3）、`tax-add`（"新增…"，主按钮）。
- 筛选行：`tax-person`（"人员"：可搜索的下拉，"全部人员"加每个人，同 2.2）。
- 表格（`grid::new_table`，可选行）：

| 键 | 列名 | 基准宽度 | 对齐 | 内容 |
|---|---|---|---|---|
| `employee_no` | 工号 | 92 | 左 | 等宽 |
| `name` | 姓名 | 80 | 左 | |
| `department` | 部门 | 110 | 左 | |
| `kind` | 扣除项目 | 150 | 左 | 字典「扣除项目」的名称（子女教育、3 岁以下婴幼儿照护……） |
| `amount` | 每月金额（元） | 150 | 右 | `format_cents`。"超过参考标准"不在表里画记号——那条提醒是服务层在**保存时**对照参考标准后返回的（`save_tax_deduction` 的返回值），列出来的记录上没有这个标记；提醒显示在保存后的横幅里（见下） |
| `start_month` | 起始（税款所属期） | 150 | 右 | `2026-03` |
| `end_month` | 结束（税款所属期） | 150 | 右 | 空显示"一直有效" |
| `status` | 状态 | 90 | 左 | 柔和标签：现行 / 未开始 / 已到期 / 已作废（按今天所在的税款所属期判定，同样只是显示上的分类） |
| `note` | 备注 | 160 | 左 | |

  工号、姓名、部门直接取 `TaxDeductionRow` 的三个字段（修订版加的，总纲 3.6；8.1 第 9 条已裁定）。
- 表格下面一行小字（编号 `tax-reference-note`，写死的一句，不取数）："参考标准（录入提示，不是上限）在「工资规则 › 专项附加扣除参考标准」里维护。"
- 底部操作行：`tax-void`（"作废…"）、`tax-edit`（"修改…"），同 2.2。
- 保存后的提示（编号 `tax-banner-traceback`，可关的 `Alert::warning`；返回值为空就不画）：`save_tax_deduction` 返回的句子逐条显示，不拦。两种：追溯——"这段日期落在已封账的月份：已封账月份的工资不变，从当前编辑中的月份起按累计数补扣回来。"（二期方案 5.6）；超过参考标准——"「住房租金」的现行参考标准是每月 ×× 元，你填的是 ×× 元，请核对"（服务分册 4.4 节；参考标准只是录入提示，不是上限，总纲 WP29）。保存成功的同时弹一条提醒通知（同一句话）——对话框一关，字段下面就看不见了。
- 空状态 `tax-empty`："还没有扣除记录。员工交来扣除信息后点「新增…」登记；扣缴端能导出的话点「导入…」。"

#### 2.3.1 新增 / 修改扣除记录（对话框 `tax-form`，宽 720）

| 编号 | 说明 | 控件 | 必填 | 说明 | 校验与出错提示 |
|---|---|---|---|---|---|
| `tax-employee` | 人员 | 可搜索的下拉 | 是 | 修改时只读 | "请选择人员" |
| `tax-kind` | 扣除项目 | `Choice`（字典「扣除项目」，`service.dict_options`，`crates/hr-app/src/catalog.rs:318`） | 是 | | "请选择扣除项目" |
| `tax-amount` | 每月金额（元） | 输入框 | 是 | | 不是金额："金额要填数字，例如 2000.00"；负数："金额不能是负数" |
| `tax-from` | 起始（税款所属期） | 年月栏 | 是 | | "起始月份要写成 2026-03 这样的年月" |
| `tax-to` | 结束（税款所属期，可不填） | 年月栏 | 否 | 空 = 一直有效 | 早于起始："结束月份不能早于起始月份" |
| `tax-note` | 备注 | `Textarea` | 否 | | |

- 表单最上面的说明（次要色，编号 `tax-period-note`）："起止月份按**税款所属期**填，不是工资月份。员工 6 月才报 3 月起的扣除，起始月就填 3 月——系统在当前月份按累计数自动少扣，不用改以前的月份。"（二期方案 5.4 的例子；总纲 WP29 的风险提示）
- 金额框下面一句固定的说明（`hint_line`，编号 `tax-amount-hint`，次要色）："参考标准只用来提醒，不是上限（大病医疗据实扣除、租金分城市）。"保存时超过参考标准的那句提醒由服务层返回，显示在页面的横幅里（2.3）。不在填的时候由界面去比：界面要比就得自己取参考标准、自己下判断，那是服务层的事。
- 按钮：取消、确认 `tax-save`（"保存"）。成功后同 2.2（通知不写金额："已保存 某某的子女教育扣除，自 2026-03 起"）；服务层报的时段重叠等 `Issues` 写到对应字段下面（`tax-from-problem` / `tax-to-problem`），文字来自服务层。
- 作废：`ReasonForm` 加红色确认（`tax-void-confirm`，"确认作废"），影响范围："作废后这条扣除不再参与计算；已封账的税款所属期不变。"、"这次作废（含原因）会记进操作日志。"

#### 2.3.2 期初累计数小向导（对话框 `tax-opening`，带表格的对话框，宽 920）

只在启用不在纳税年度第一个税款所属期时用一次（默认口径问题 9）。三步（`Stepper::new("opening-steps")`，序号是组件自己画的，标题里不写"第几步"，`AGENTS.md` 第 10 节"步骤条"）：

1. **选年度**（`opening-form`，`Form::new().columns(2)`）：`opening-year`（"纳税年度"，四位数字，必填，"年份要写成 2027 这样的四位数"）、`opening-as-of`（"截至哪个税款所属期"，年月栏，必填，默认上一年度的 12 月）、说明一行："启用正好在年度第一个税款所属期时全部为零，不用录；这个向导只在启用时用一次。"点"下一步"时按这两个值取默认值（见第 2 步）。
2. **核对**（带表格的对话框版面：定高的内容区里放步骤条、说明行和 `grid::host`）：进到这一步时调 `tax_opening_drafts(纳税年度, 截至期)`（修订版加的用例，总纲 3.6）——每个没作废的员工一条，带着工号、姓名、部门、任职受雇月份数的默认值（服务层从 max(本纳税年度 1 月, 最初入职月份) 数到截至期估的，只是个起点，保存时同样过领域层的 `check_opening`）、是不是已经录过（`recorded`）。左边是人员表（`opening-table`，可选行：工号、姓名、部门、任职受雇月份数（默认值）、是否已录——录过的带一个中性的柔和标签"已录"），右边是选中那个人的表单（`opening-row-form`）：`opening-income`（累计收入）、`opening-special`（累计专项扣除（三险一金个人部分））、`opening-extra`（累计专项附加扣除和其他扣除）、`opening-tax`（累计已预扣预缴税额）、`opening-months`（任职受雇月份数，带默认值）；四个金额都是"元"的输入框，没录过的人是空的，`FormReader::cents` 解析（`crates/hr-ui/src/support.rs:727-740`）；已经录过的人带出库里存的五个数（`tax_openings(年度)` 里他的那一条）。按钮 `opening-save-row`（"保存并录下一人"——只记在向导里，不写库）。
3. **保存**：说明"将保存 2026 年截至 2026-12 的期初累计数：共 N 人，清单里没有的人不动。"、`opening-confirm`（"保存"，主按钮）→ `save_tax_openings(年度, rows)`，返回 `TaxOpeningReport { written, warnings }`（修订版改的返回类型，总纲 3.6）。**保存后的提醒要显示出来**（总纲 WP29 的验收）：`warnings` 不空时对话框不关、停在这一步，在说明下面逐条列（编号 `opening-warning-{序号}`，橙色，样子同 `widgets::hint_line`）——"某（工号）：期初的累计已预扣税额比按累计收入算出来的还多，请核对。"（文字是服务层给的，每条带着姓名）；旁边 `opening-fix`（"回去改"，次要：回到第 2 步并选中第一条提醒里的那个人）和 `opening-done`（"完成"，主按钮：关对话框）。没有提醒时照旧直接关对话框、弹通知"已保存 2026 年的期初累计数：N 人"。**被拒**（某一行是错误：截至期的年份和纳税年度不一致、任职受雇月份数超过截至期的月份数、任何一项累计金额是负数——文字来自领域层的 `check_opening`；服务分册 4.4 节）：整批不写，对话框不关、回到第 2 步，原因列在右边表单的最下面（`opening-row-problem`）。被拒的每一条 `Issues` 的 `field` 是那个人的工号、文字前面带"某（工号）："（总纲 3.6 第 2 轮修订，8.1 第 28 条已采纳）：界面按工号在左边人员表里选中那个人，涉及的输入框描红；涉及几个人时都列出来，先选中清单里排在最前的那一个，改好再保存时下一个人自然轮到。

向导底部按钮：`opening-cancel`（"取消"；这是自己拼的对话框，不用 `form_dialog` 的 `dialog-cancel`，0.2）、`opening-prev`（"上一步"，次要）、`opening-next`（"下一步" / 最后一步是 `opening-confirm`）。第 1 步填错进不了第 2 步。总纲 1.2 定了第 1 步不做期初累计数的文件导入，所以这个向导**只做手工录入**（8.1 第 11 条已裁定）。

#### 2.3.3 导入扣除记录

`tax-import` → `support::pick_files(false)` → `preview_deduction_import(path)` → 预览对话框（版面同 2.5 的第 2 步：汇总行"新增 N 条 · 修改 N 条 · 跳过 N 条 · 有问题 N 条"，加文件名和工作表名；下面是问题表：Excel 行号、说明）→ `tax-import-confirm`（"确认导入"，`has_errors` 时禁用）→ `apply_deduction_import(path)`（服务层先自动备份再写）→ 通知"已导入：新增 N 条、修改 N 条、跳过 N 条"。预览里只有计数和问题清单，没有逐行的数据（`SimpleImportPreview` 的字段就这些，服务分册 3.6 节）；问题表一行都没有时写"没有发现问题的行。"，那一步就没有表格可量高度。

### 2.4 工资规则（WP30、WP31、WP32）

参数页：每个键现在生效的值、历史各版本；改的时候写"自哪个月起"，并标明这一类按工资月份还是按税款所属期取值（二期方案 7.3）。结构上照一期的系统参数页（`crates/hr-ui/src/pages/parameters/mod.rs:369-563`）：带滚动条的分组卡片，窗口最大化时列表限宽 1180px（`:535`），滚动容器里的卡片禁止收缩（`:377-385`）。

```text
工资规则                                                   ← 页头
算薪和个税用到的比例、标准都在这里维护。每一项带生效月份：旧的月份仍按旧值复算。

┌ 工资规则（按工资月份取值）  共 13 项 ────────────────────────────────────────────────────────────────────────┐
│ 固定工资比例    固定工资 = 年度薪酬 × 它 ÷ 12                     [0.40    ] 自 [2027-01] [历史版本…] [保存] │
│ …                                                                                                            │
│ 法定节假日      不足月折算要用的工作日之外的日子          已设置 N 个日期（自 2027-01）  [编辑…] [历史版本…] │
│ 几号发工资      每月几号发（1～31）                     还没有设置   [     ] 自 [    -  ] [历史版本…] [保存] │
├ 个税参数（按税款所属期取值）  共 3 项 ───────────────────────────────────────────────────────────────────────┤
│ 减除费用标准（每月）                                               [5000.00] 自 [2027-01] [历史版本…] [保存] │
│ 预扣率表（工资薪金）                                              共 7 级（自 2027-01）  [编辑…] [历史版本…] │
│ 专项附加扣除参考标准                                              共 7 项（自 2027-01）  [编辑…] [历史版本…] │
├ 工资项目  共 26 项 ───────────────────────────────────────────────────────────────────────────── [新增项目…] ┤
│ ┌──────┬────────────┬────────────┬──────────────┬────────────┬──────┬──────────────┬──────────────┬──────┐   │
│ │顺序  │名称        │类别        │数值来源      │计入应发    │…     │计税属性      │取整方式      │状态  │   │
│ │1     │年度薪酬    │发放项      │薪酬标准      │—           │…     │计入应税收入  │到分          │启用  │   │
│ └──────┴────────────┴────────────┴──────────────┴────────────┴──────┴──────────────┴──────────────┴──────┘   │
│ 选中一行后：                                                                               [停用]    [修改…] │
└──────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

#### 2.4.1 参数行（WP30）

每个键一行，一行的样子同一期系统参数（`crates/hr-ui/src/pages/parameters/mod.rs:393-529`）：左边名称加说明，中间是当前值，右边按钮。三张卡片：`rule-group-pay`（工资规则，13 个键——修订版加了「封账对比时"变化大"的阈值」`pay.close_change_ratio`，比例，参考值 0.10，这一行和其他比例一样填）、`rule-group-tax`（个税参数，3 个键；两片的标题里写明"按工资月份取值""按税款所属期取值"）、`item-card`（工资项目，2.4.4）。编号的规则同一期 `element_prefix`（`:94-96`）：键里的点换成连字符，例如 `pay.fixed_ratio` → `rule-pay-fixed-ratio-*`。

| 编号后缀 | 是什么 | 说明 |
|---|---|---|
| `-row` | 这一行 | `div().id(..).test_support()` |
| `-value` | 值的输入框或下拉 | 比例、数值、金额是输入框（宽 160px）；选择、取整方式是下拉（宽 240px）。**比例框里填的就是存库的小数文本**（`0.40`；领域分册的 `parse_ratio` 只认 0 到 1 之间、最多 4 位小数的写法，`domain.md` 2.3 节），框下面一句写死的说明（`-hint`，次要色）："填 0 到 1 之间的小数，0.40 表示 40%"——界面不做百分数换算（总纲 WP30 留给界面分册定，理由见七、2）。当前值来自 `PayRuleView.current`（按"今天"所在的月份取的那一版，服务分册 4.5 节）；`current` 为空就是"还没有设置"，输入框是空的 |
| `-from` | 自（生效月份） | 年月栏，必填；默认带出当前这一版的生效月份（改值就是覆盖这一版），填一个更晚的月份就是另存一版、旧的原样留着。这一类按工资月份取值的写"自（工资月份）"，按税款所属期的写"自（税款所属期）"（文字用 `PayRuleView.scope`）。生效月份早于最后一个工资月份时，下面给一句提醒（`-from-hint`，橙色）："这一版改了之后，生效月份之后的编辑中的月份都按新值重算（工资表会提示'结果不是最新的'）；已封账的月份不变。" |
| `-save` | 保存 | 内容改过才是主按钮，没改是灰的次要按钮（同一期 `:513-526`） |
| `-history` | 历史版本… | 打开 2.4.2 |
| `-fill` | 按现行工资表填入 / 按现行政策填入 | 只在这一项**还没有任何值**（`PayRuleView.current` 为空）**而且有参考值**（`PayRuleView.reference` 有值）时出现：工资规则叫"按现行工资表填入"，个税参数叫"按现行政策填入"。参考值是领域层的 `default_value`（`domain.md` 1.2 节）；发薪日两项和法定节假日没有参考值（`domain.md` 2.3 节；`pay.holidays` 没有任何版本时当成空清单，总纲 3.5），所以它们没有这个按钮，直接在框里填；修订版加的「封账对比时"变化大"的阈值」（`pay.close_change_ratio`，参考值 0.10）有参考值，所以它有这个按钮。点了把参考值填进输入框（结构化的三项填进编辑器的各行）和生效月份（当前月），**不点保存不写库**（总纲 1.5 第 1 条） |
| `-edit` | 编辑… | 结构化的三项（法定节假日、预扣率表、专项附加扣除参考标准）才有，打开 2.4.3 的编辑器 |
| `-note` | 说明（可不填） | 输入框，例如依据哪份文件；随这一版一起保存 |

保存：`save_pay_rule(key, effective_from, value, note)`。同键同生效月份再保存是覆盖（总纲 WP14）。成功后弹通知"已保存「参数名称」，自 2027-01 起"（不写值），这一行重取；失败（非法值的文字来自领域层 `validate_rule`）写在这一行下面（编号 `rule-…-problem`，样子同 `widgets::problem_line`），输入框描红。

#### 2.4.2 历史版本（对话框 `rule-history`，宽 720）

`window.open_dialog` 自己拼：标题"「参数名称」的历史版本"，一张只读的表（`rule-history-table`，`grid::new_table`，可选行）：自（生效月份）、值、说明、状态、操作。数据是 `PayRuleView.versions`（没作废的，新的在前）加 `voided`（已作废的）；"现行"就是其中和 `current` 同一版的那一条（按 `id` 对）。"值"一列显示存库的值文本（`PayRule.value_text`，例如 `0.40`、`5000.00`），界面不把它翻译成别的写法；结构化的三项的值是一段 JSON，"值"一列写成"共 7 级""共 7 项""N 个日期"——用领域层的解码函数（`pay_rule::parse_*`）数行数（总纲 8.4 第 3 条；函数在 `domain.md` 1.3 节，`:193-198`；解码不了的值写"（在编辑器里看）"），界面不自己拆 JSON。内容区定高 320px，表格才有高度。操作列里非现行、未作废的版本有 `rule-version-void-{序号}`（"作废…"）→ `ReasonForm` 加红色确认 → `void_pay_rule(id, reason)`，影响范围："作废后取值回到前一版；编辑中的月份按前一版重算，已封账的月份不变。"、"这次作废（含原因）会记进操作日志。"现行的那一版不给作废（要换值就改它的值，或另存一版）。按钮：`dialog-close`（"关闭"）。

#### 2.4.3 结构化参数的编辑器（WP31，`pay/tax_table.rs`）

照一期退休年龄表编辑器的做法（`crates/hr-ui/src/pages/parameters/structured.rs:427-536`：每一行是一个带小标题的输入格横排、顶部是说明加"按现行政策填入"和"添加一条"、每行末尾"移除"）。它是 `pub(super)`、只对 `parameters` 模块可见（`:23-29`、`:58-71`），那个文件归 WP36 改（加银行卡号一项），所以**不改它**，在 `pay/tax_table.rs` 里照着另写（总纲 2.8 和 WP31 都把这个选择交给界面分册）。"添加一条"放在顶上（`AGENTS.md`第 10 节"长列表的添加按钮放顶上"）。

| 编辑器 | 对话框编号 / 宽度 | 每一行 | 顶部的按钮 | 自（生效月份） | 保存前的校验（文字来自领域层 `validate_rule`，出错写到 `…-problem`） |
|---|---|---|---|---|---|
| 预扣率表 | `taxtable-form`，860 | `taxtable-up-to-{行}`（上限（元），最后一级只读写"无上限"）、`taxtable-rate-{行}`（预扣率，填小数，`0.03` 表示 3%）、`taxtable-quick-{行}`（速算扣除数（元）） | `taxtable-fill`（"按现行政策填入"）、`taxtable-add`（"添加一级"）；每行 `taxtable-remove-{行}`（"移除"） | `taxtable-from`（税款所属期，必填） | 至少一级；上限从小到大；最后一级没有上限；预扣率在 0 和 1 之间——出错写到行号："第 2 级的上限要大于第 1 级" |
| 专项附加扣除参考标准 | `dedstd-form`，860 | `dedstd-kind-{行}`（项目，下拉：字典「扣除项目」）、`dedstd-amount-{行}`（参考标准（元 / 月））、`dedstd-note-{行}`（说明，如"每个子女"） | `dedstd-fill`、`dedstd-add` | `dedstd-from`（税款所属期） | 至少一项；金额不是负数。说明行写明"参考标准只用来在录入时提醒，**不是上限**（大病医疗据实扣除、租金分城市）" |
| 法定节假日 | `holidays-form`，720 | 一个 `Textarea`（`holidays-text`，"每行一个日期，`2027-01-01`"；也可以从 Excel 里复制一列日期粘进来），下面实时显示"认出 N 个日期；第 3 行不是日期" | 无（这一项没有参考值，`-fill` 不出现） | `holidays-from`（工资月份） | 每一行都认得出来才保存（用领域层的 `parse_day` 逐行认，`crates/hr-domain/src/dates.rs:176`；领域分册 2.3 节认节假日也是它） |

对话框的确认键都是 `…-save`（"保存"）。"按现行政策填入"填的是参考值（二期方案 5.4 的两张表，来自领域层的 `default_value`，`PayRuleView.reference` 带给界面），填入后仍要核对、点保存才写库。保存后 `tax_check`、计算用的是新表（总纲 WP31 的验收）。编辑器的行和值文本之间的换算——打开时把值文本拆成各行（`parse_*`）、保存时把各行拼回值文本（`format_*`）——**不写在界面里**，一律调领域层 `pay_rule` 的编解码函数（总纲 8.4 第 3 条裁定：`parse_withholding_table` / `format_withholding_table`、`parse_deduction_standards` / `format_deduction_standards`、`parse_holidays` / `format_holidays`——领域分册 2026-12-22 的修订版已经列出这六个函数和 `resolved_versions`（`domain.md` 1.3 节，`:193-200`）；金额在 JSON 里是十进制文本，界面不拼也不拆——拼错就是 `AGENTS.md` 红线 6 的事）。法定节假日编辑器的文本框（`holidays-text`）每行一个日期，保存前用 `format_holidays` 编码；"认出 N 个日期；第 3 行不是日期"的实时提示用 `parse_day` 逐行认。WP31 开工时先核对这几个函数已经做出来（WP3 做；没有就先催 WP3，不在界面里自己拼）。

#### 2.4.4 工资项目（WP32，`pay/items.rs`）

卡片 `item-card`（在滚动列表里给固定高度 480px，表格才有高度）：标题"工资项目"、汇总"共 N 项"（`item-summary`）、右上 `item-add`（"新增项目…"）。表格 `item-table`（`grid::new_table`，可选行，一行一个项目，按 `sort_order`）：

| 键 | 列名 | 基准宽度 | 内容 |
|---|---|---|---|
| `sort_order` | 顺序 | 60 | 右对齐 |
| `name` | 名称 | 170 | 列名用 HR 的日常用语 |
| `kind` | 类别 | 100 | 字典「工资项目类别」的名称 |
| `source` | 数值来源 | 110 | 从档案带过来 / 薪酬标准 / 手工录入 / 按公式算 |
| `formula` | 公式 | 150 | 公式槽的人话名称（服务层给）；没有写"—" |
| `in_gross` | 计入应发 | 90 | 勾 / — |
| `in_social_total` | 计入社保合计 | 120 | 勾 / — |
| `tax_attribute` | 计税属性 | 170 | 与计税无关 / 计入应税收入 / 税前扣除的三险一金 / 其他扣除 |
| `in_union_base` | 计工会经费基数 | 130 | 勾 / — |
| `rounding` | 取整方式 | 150 | 到分 / 到元、四舍五入…… |
| `export_column` | 导出列 | 90 | 现行表的列字母 |
| `status` | 状态 | 90 | 柔和标签：启用 / 停用 |

各列的文字都是服务层给的名称（枚举的 `label()`，总纲 3.2）。底部操作行：`item-toggle`（"停用"，`quiet_danger_button`；停用的项目显示"启用"）、`item-edit`（"修改…"，主按钮）。

- **修改 / 新增项目**（对话框 `item-form`，宽 760，`Form::new().columns(2)`）：`item-name`（名称，必填）、`item-sort`（顺序，整数，必填）、`item-kind`（类别，下拉，必填）、`item-source`（数值来源，下拉，必填）、`item-formula`（公式，只读的说明）、四个勾选框 `item-in-gross`（计入应发工资）、`item-in-social`（计入社保公积金合计）、`item-in-union`（计入工会经费基数）、`item-tax-attribute`（计税属性，下拉，必填）、`item-rounding`（取整方式，下拉，必填）、`item-export-column`（导出列，如 `K`；说明"对应现行表的列字母，留空不导出；两个项目可以对应同一列"）、`item-note`（说明，`Textarea`）。预置且程序依赖的项目（`builtin`）：编码、种类、来源、公式不能改——这几项画成只读（`support::locked_text_field` 那样保持原样、光标进得去，`crates/hr-ui/src/support.rs:197-214`），下面一行小字"预置的项目，这一项不能改；其余都可以改"（总纲 3.1.1）。确认键 `item-save`。服务层拒绝时（停用带公式的项目、两个项目抢同一个公式槽、扣款项同时勾"计入应发"和"计入社保合计"——领域分册 1.3 节的 `check_item_attrs`）`Issues` 写到对应字段下面，文字来自服务层。
- **新增项目的编码不让使用者填**：编码是列设置（`ui.payroll.columns`）、日志、快照里的键，界面上不显示，也不该让 HR 自己编一个英文单词。照一期字典取值的做法——界面只给名称（`add_dict_item`，`crates/hr-app/src/catalog.rs:422-437`），`save_dict_item` 见编码为空就起一个（`:353-355`）——表单里没有编码一栏，界面交上去的 `code` 留空，由服务层起一个。起编码的函数（`suggest_code` / `new_code`，`crates/hr-app/src/catalog.rs:29`、`:71`）是 `pub(crate)`，界面调不到，所以只能由服务层在这一个用例里做。总纲 8.4 第 21 条已裁定：编码由服务层起（总纲 3.6 的 `save_pay_item`，`code` 为空时由服务层起一个，起法写进服务分册、用到的编码前缀走常量）；界面不设编码一栏。
- **停用**：直接做（可以再启用，不用填原因），成功后通知"已停用「××」"；被服务层拒绝时弹出错通知，文字是服务层给的。
- 改名后工资表的列名跟着变（总纲 WP32 的验收）：工资表每次取 `PayrollView.items`，不需要额外联动。

### 2.5 薪酬标准批量导入向导（WP28，`pay/standards_import.rs`）

`std-import` 打开。**带表格的对话框**不用 `support::form_dialog`（它的内容区是限高滚动的，表格在里面拿不到高度，`AGENTS.md`第 10 节"要占满可用高度的表格不能包"），改用 `window.open_dialog` 自己拼：`dialog.title(..).w(px(920.))`，内容区 `div().id("<对话框编号>-body").test_support()`（这里是 `std-import-body`；**不要**再用 `dialog-body`——那是 `form_dialog` 的固定编号，嵌套在它上面或下面时会撞号，6.1）高度固定为"窗口高度 − 180px"（`support::form_dialog` 里的同一个约数，`crates/hr-ui/src/support.rs:257`、`:289`），里面是纵向布局：步骤条（`flex_shrink_0`）→ 每一步的说明行（`flex_shrink_0`）→ 表格外面套一层 `div().id("<对话框编号>-table").test_support()`（`table_fit::host` 的容器没有登记，测试找不到它，`crates/hr-ui/src/table_fit.rs:237-240`），再放 `grid::host(..)`（`flex_1().min_h_0()`）。底部 `DialogFooter`，关闭按钮的编号也各对话框自己起（不用 `dialog-cancel`）。

| 步 | 标题 | 内容 | 底部按钮 |
|---|---|---|---|
| 1 | 选文件 | 居中的选文件区：`std-import-pick`（"选择文件…"，主按钮，`support::pick_files(false)`）、说明"Excel 的第一张工作表，表头在第 1 行，一共六列，文字分别是：工号、姓名、发法、金额（元）、生效月份、备注。列的顺序不限。发法填「年薪制」或「固定月金额」，生效月份写成 2027-01 这样的形式，备注可以不填。只在本机读取、不外传。"（格式按服务分册 4.9 节；最后一句同一期导入第一步的话，一期设计方案 5.8 节。2026-12-25 施工后改过措辞：原来把填法写在括号里，照着做表的人会把括号连同里面的字写进表头，导入时报"缺了发法、生效月份"；现在表头的文字单独列出来、填法另起一句，`standards_import.rs` 的 `FILE_NOTE` 单元测试没有盯这两处一致，改其一时要一起改） | `std-import-cancel`（取消）、`std-import-next`（下一步，没选文件时禁用） |
| 2 | 预览 | 汇总行（`std-import-summary`，先写文件名和工作表名）："新增 N 条 · 修改 N 条 · 跳过 N 条（和已有的一样）· 有问题 N 条"；`has_errors` 时另起一行红字"有问题的行要先在文件里改掉，这次不会写入。"下面是问题表 `std-import-problems`（`grid::new_table`，可选行）：Excel 行号、说明（工号找不到、金额不是数字或为负、发法认不出、生效月份认不出、在中间插一段造成重叠……文字来自服务层）。预览里**没有逐行的数据**：服务层的 `SimpleImportPreview` 只给计数和问题清单（服务分册 3.6 节），所以没有"只看有问题的行"的勾选框，要核对内容回头核对文件。问题一行都没有时那一块写"没有发现问题的行。"，这一步就没有表格 | `std-import-prev`（上一步）、`std-import-next`（"下一步"，`has_errors` 时禁用）、`std-import-repick`（换一个文件…） |
| 3 | 确认写入 | 说明："将新增 N 条、修改 N 条，跳过 N 条。写入之前程序会先自动备份；导入结果记进操作日志。" | `std-import-prev`（上一步）、`std-import-confirm`（"开始写入"，主按钮，后台做时禁用并画 `Spinner`） |
| 4 | 完成 | "已导入：新增 N 条、修改 N 条、跳过 N 条。"、`std-import-log`（"去操作日志看记录"）→ `Navigator.go(Go::Page(Page::AuditLog))` | `dialog-close`（关闭） |

同一期导入向导的规矩：步骤条可以点回走过的步骤；每一步占满内容区、整块 `flex_shrink_0`（除了带表格的那一步）；预览的问题表要有真正的高度（`table_heights.rs` 要覆盖到，6.1；所以那个用例要用一份带问题行的文件）。

### 2.6 四个页面的登记（WP20）

- `crates/hr-ui/src/pages/pay/mod.rs`：一行用途说明加 15 个 `mod`；页面实体都是 `pub struct`，构造函数同一期的签名 `(service: Arc<HrService>, hub: &Entity<DataHub>, window, cx)`（`crates/hr-ui/src/pages/mod.rs:48-56`）。
- 空壳页面只画 `widgets::page_header(页面名, "这一页还在施工中。")`，让 `cargo check -p hr-ui` 过、`a11y_ids` 和 `shell` 两个测试能跑；WP41 之前全部被替换（总纲 WP20）。
- 页面里的跳转都经 `Navigator`（`crates/hr-ui/src/support.rs:744-772`）：工资表的横幅"去薪酬标准"、税额核对里"去个税资料"、导入完成后"去操作日志"。

## 三、工资表页面的两种做法

两种做法共用同一个可编辑表格组件（WP22 的 `src/editable_grid.rs`）：列声明、当前格、进入编辑、跳格、粘贴的解析和落点、每批改动的回调都一样；区别只在它挂在哪——A 直接就是工资表那张表，B 是对话框里的一张小表（总纲 WP22 的风险与注意）。算工资、校验、写库都在服务层，两种做法都不影响"工资怎么算"（二期方案第 8 章）。

### 3.1 共同的部分：可编辑表格组件怎么用现成组件拼

| 要做的事 | 用的现成组件和做法 | 依据 |
|---|---|---|
| 表格本体 | `DataTable` + `TableState` + 自己的委托（`TableDelegate`），外包 `table_fit::host`（表格有高度、列宽跟着伸缩、避开组件库写死的 `table` 编号） | `组件库 src/table/data_table.rs:100-276`，`crates/hr-ui/src/table_fit.rs:222-264` |
| 选中格、双击 | `TableState::new(..).cell_selectable(true)`；单击选中格、双击都发事件（`SelectCell`、`DoubleClickedCell`），组件库自己管当前格和高亮 | `组件库 src/table/state.rs:98-111`、`:643-646`、`:1252-1300` |
| 只读列不参与 | 只读列 `Column::selectable(false)`：选不中、双击不发事件、方向键跳过 | `组件库 src/table/column.rs:196-215`，`state.rs:1266-1275`、`:1326-1329` |
| 固定列 | `Column::fixed_left()`（必须排在最前）；组件库的固定列功能在 1.0.0 里总是开着 | `组件库 src/table/column.rs:164-182`，`state.rs:456`、`:545` |
| 单元格里的编辑框 | 页面（组件）持有一个 `Entity<InputState>`，委托的 `render_td` 在"正在编辑的那一格"画 `Input::new(&cell_input).id(format!("{前缀}-cell-{行}-{列}"))`，其余格画文字。第 0 期就是这么做的 | `spikes/p0-validation/src/app.rs:190-197`、`:239-257`、`:594-624` |
| 进入编辑 | 读这一格现在的文字 → `input.set_value(..)` → `input.focus(..)` → `table.set_selected_cell(行, 列)` | `spikes/p0-validation/src/app.rs:614-621`，`组件库 src/table/state.rs:931-933` |
| 回车确认并跳格 | 订阅输入框的事件，`InputEvent::PressEnter { .. }` 时确认：单行输入框按回车只发事件、不吞按键 | `spikes/p0-validation/src/app.rs:568-591`，`base src/input/base/state.rs:2713-2723` |
| Tab 确认并右跳 | **组件库的表格没有绑定 Tab**：`DataTable` 只绑了 Esc 和方向键、Home / End / PageUp / PageDown（`组件库 src/table/data_table.rs:17-30`；`state.rs:350` 的说明写着 Tab 可以导航，源码里没有对应的绑定）。单行输入框把 Tab 绑在 `IndentInline` 上并且会往外传播（`base src/input/base/state.rs:236-237`、`:10583-10586`），外壳根节点又把 Tab 绑成焦点遍历（`base src/root.rs:42-52`）。所以由组件自己在表格外面那层容器上设按键上下文、绑 `tab` / `shift-tab`，动作里先确认再调 `set_selected_cell` 跳到下一个可编辑的格（跳到看不见的列时再调 `scroll_to_col`，`state.rs:727`）。这把按键能不能在外层上下文里接住、又抢在根节点之前，是小验证第 2 项要证实的事 | 同左 |
| Esc 取消 | 表格自己的按键上下文里绑 `escape`：正在编辑就取消这一格（恢复原文、保持选中），没在编辑就交给组件库（它绑了 `escape` → `Cancel` 清选择，`data_table.rs:20`） | 同左 |
| Ctrl+V | 按键上下文里绑 `ctrl-v`（第 0 期的 `PasteIntoGrid` 就是这么做的），读剪贴板 → 解析 → 落点计算 → 回调给页面 | `spikes/p0-validation/src/app.rs:29-42`、`:642-683` |
| Ctrl+Z / Ctrl+Y | 不在编辑时由组件的按键上下文处理（调页面的撤销 / 重做）；正在编辑时输入框自己的按键上下文更深，先接住，是输入框自己的撤销 | `base src/input/base/state.rs`（输入框的按键绑定都在 `init` 里） |
| 让表格拿到键盘焦点 | 单击表格组件库就会把焦点交给它（`track_control_focus`），Ctrl+V 才有派发路径 | `组件库 src/table/data_table.rs:275`，`spikes/p0-validation/tests/ui.rs:86-95` |
| 读屏 | 委托实现 `cell_label`；编辑框有唯一编号 | `组件库 src/table/delegate.rs:173-175` |

组件对外的样子（WP22 的验收清单，总纲）：

```text
EditableGrid
  列声明   GridColumn { key, title, base, align, editable: bool, fixed, kind: Text | Amount }
  事件     Commit { changes: Vec<(行, 列, 原文)> }     一批确认过的改动（单格一批，或整块粘贴一批）
           Paste { text, 锚点: (行, 列) }               使用者按了 Ctrl+V 或点了"粘贴"，解析前交给页面
           Move { 行, 列 }                              当前格变了
  状态     当前格、正在编辑的格（界面测试读）
```

页面拿到 `Commit` 就走 `preview_entries` → `set_entries(.., EntrySource::Single)`（单格），拿到 `Paste` 就解析、算落点、弹预览（整块），确认后 `set_entries(.., EntrySource::Pasted)`。校验和写入不在组件里。

### 3.2 做法 A：表格内直接编辑（就地编辑）

就是 2.1 写的版面：工资表那张表本身就是可编辑表格组件。

- 版面：一张表 26 列，前四列固定，其余横向滚动；手工列白底、公式列浅灰底；合计行在表格下面。
- 组合：`table_fit::host(&table, &page).key_context("payroll-grid").on_action(..)`（按键上下文设在这一层，它是 `DataTable` 的上级）`.child(DataTable::new(&table)…)`；编辑框画在被编辑的那一格里。
- 使用者的操作：双击 → 打字 → 回车或 Tab 确认并跳格；在表格里 Ctrl+V → 预览 → 确认。
- 改完立刻看到结果：`set_entries` 返回新的 `PayrollView`，同一行的应发、个税、实发马上变（它们在右边，可能要横向滚动才看得到——这是 A 的一个实际缺点，见 3.4）。

### 3.3 做法 B：编辑时弹出小表格窗口

工资表页面的表**保持一期的只读表格**（行可选、单元格不可选，`row_selectable(true).cell_selectable(false)`，`crates/hr-ui/src/pages/employees.rs:330-335`），手工项的录入放进一个对话框里的小表。对话框里的那张表用的还是 3.1 的组件。

```text
┌ 编辑手工项 —— 2027 年 1 月工资表 ───────────────────────────────────────────── [关闭] ┐
│ 双击修改 · Tab / Enter 跳格 · Ctrl+V 从 Excel 粘贴（先预览）     [粘贴] [撤销] [重做] │
│ ┌────┬────┬───────────────────────────────────────┬────┬────────┬────────┬────────┐   │
│ │工号│姓名│考勤扣款│驻村补贴│代扣养老 … 代缴公积金│备注│应发工资│代扣个税│实发工资│   │
│ │固定│固定│（白底，可编辑，横向滚动）             │    │(固定在 │右边，只│读)     │   │
│ ├────┼────┼───────────────────────────────────────┼────┼────────┼────────┼────────┤   │
│ │合计│    │12,000.00 │ …                          │…   │…       │…       │…       │   │
│ └────┴────┴───────────────────────────────────────┴────┴────────┴────────┴────────┘   │
│                                                                                [完成] │
└───────────────────────────────────────────────────────────────────────────────────────┘
```

- 版面：对话框宽 1240px（1366 的窗口里两边各留约 60px），内容区高度 = 窗口高度 − 180px（约 588px，1366 × 768 下），表格拿去掉工具行、合计行之后的高度（约 9 行数据）。列：工号、姓名（左固定）；9 个手工列（考勤扣款、驻村补贴、七项代扣）；备注；右边固定三列只读的结果（应发工资、代扣个人所得税、实发工资，`Column::fixed_right()`），让人一边录一边看结果——这是 B 能补上 A 那个缺口的办法。各列基准宽度同 2.1.2，合计约 1940px，在对话框里仍然要横向滚动，但比 A 的 3250px 短得多。
- 入口：工具行的"编辑手工项…"按钮；在主表上双击某一行也打开，并滚到那个人（主表保持行选择，用 `TableEvent::DoubleClickedRow`，`组件库 src/table/state.rs:94-95`）。
- 组合：`window.open_dialog(..)`，对话框里是带表格的版面（2.5 开头的做法：定高的内容区，表格 `flex_1().min_h_0()`）；表格的编辑框编号用另一个前缀（`pay-edit-cell-{行}-{列}`），不和主页面的编号撞。对话框有焦点陷阱，Esc 默认关对话框——组件要先处理 Esc（取消这一格的编辑并拦住，不再关对话框），这是 B 特有的一处要验证的事。
- 每次确认仍然走 `set_entries`，返回的新数据同时更新对话框里的小表和底下的主表；关掉对话框时主表已经是新的。
- 限制（写进 `grid-spike.md` 的 B 部分）：每次录数多一步"打开对话框"；主表上不能直接改；对话框里最多同时看 9 行左右，人多时要滚动；两个表格同屏（主表 + 对话框），组件库写死的 `table` 编号靠各自的 `table_fit::host` 容器区分（一期组织页三张表已经这么做过）。

### 3.4 代价和风险

| 比较项 | A 就地编辑 | B 弹出小表格窗口 |
|---|---|---|
| 使用者的步数 | 最少：双击就改 | 每次多一步打开对话框；主表上的双击是捷径 |
| 录数时看得到结果 | 公式列在右边，要横向滚动才看得到应发、个税、实发 | 右边固定三列结果，边录边看 |
| 横向滚动 | 26 列约 3250px，滚动距离长 | 15 列约 1940px |
| 按键处理 | 主表同时承担"浏览"和"编辑"：Tab、Esc、Ctrl+V、Ctrl+Z 都设在页面这一层，要和外壳的快捷键（Ctrl K）、根节点的 Tab 焦点遍历、离开页面时的"没保存"判断共处 | 只在对话框里处理，范围小；多一处"Esc 别关对话框" |
| 编辑框在表格里 | 编辑框画在虚拟化的行里：被编辑的格随横向 / 纵向滚动离开视野时，输入框元素不再画出，但焦点还在它身上——按键还有没有去处、值会不会丢，要验证 | 一样要验证，但对话框里的表窄得多，撞上的机会少 |
| 和一期表格做法的关系 | 主表从"行可选"变成"单元格可选"，一期的 `table_fit`、无障碍编号、表格高度这些做法要在新的设置下重新成立 | 主表一行不改，一期验证过的东西原样有效 |
| 无障碍 | 26 列 × N 行的格子里还嵌着输入框，编号要逐个核对 | 同 A，但只在对话框打开时 |
| 开发量（相对） | 组件 + 接入，少一个对话框 | 组件 + 对话框 + 主表和小表的数据同步 |
| 出问题时的影响面 | 手感不好就是工资表主页不好用 | 主页不受影响，最坏是退到"从文件导入" |

### 3.5 小验证验证什么、结果怎样决定选哪种

小验证（第四章）只在做法 A 的形态下做——它是两种做法里更难的那个，A 能做出来 B 一定能。**选 A 的条件**（缺一不可，都要在真实窗口 1366 × 768 和最大化下各确认一次）：

1. 四件事都做成：单格编辑、Tab / Enter 跳格（跳过只读列、跳进看不见的列时自动滚过来）、从 Excel 整块粘贴带预览、撤销重做。
2. 左侧四列固定、横向滚动正常，表格有真正的高度，放在一层和一期 `table_fit::host` 同构的容器里不出问题（验证工程不依赖 `hr-ui`，调不到真的 `table_fit::host`——那一步在 WP22 里验，4.1）。
3. 模拟无障碍激活后编号不重复。
4. 编辑中的格被滚出视野、滚回来，不丢内容、不丢按键。
5. 使用者亲手试过（双击、打字、Tab 连续录几格、粘贴一块），不觉得别扭；顺手在单元格里用中文输入法打几个字（备注要用中文）。

其中 1～4 任何一项在小验证里做不出来、两种以上的绕法都试过，或者 5 使用者不接受，就选 B。结论写进 `docs/phase2-dev/grid-spike.md`，附 B 的草图和限制（3.3）。选了 B 也不白做：WP22 照样做同一个组件，WP23 做对话框（总纲 WP22 的风险与注意）。"从文件导入"两种做法都保留，作为大批量录入的补充入口。

## 四、可编辑表格小验证（WP0）

### 4.1 目标和范围

目标：在锁定的 gpui-kit 1.0.0 上，用真实窗口确认工资表要的手感做得出来，决定工资表走做法 A 还是 B（二期方案第 8 章"第 1 步"开头的小验证；总纲 WP0）。量级小，不算正式功能，做完可以整体删除而不影响正式功能，也不影响第 0 期原有的验证（删掉三个新文件和两处登记就行）。

- 位置和文件（总纲 4.2，修订版：**并进第 0 期的验证工程 `spikes/p0-validation`，不另起工程**）：新增 `spikes/p0-validation/src/editable.rs`（表格页面的状态和绘制，`pub`，测试要驱动它）、`src/editable_main.rs`（新的二进制 `editable-grid`）、`tests/editable_grid.rs`；修改它的 `Cargo.toml`（加 `[[bin]] name = "editable-grid"`，现在只有一个 `[[bin]] name = "p0-validation"`）和 `src/lib.rs`（登记 `pub mod editable;`，现在登记着 `checks`、`app`、`win` 三个）。**根 `Cargo.toml`、`Cargo.lock` 都不改**（不新增 workspace 成员，总纲 4.2）。结论文档 `docs/phase2-dev/grid-spike.md`、截图 `docs/screenshots/phase2-spike-*.png`。原有的 `main.rs`、`app.rs`、`autopilot.rs`、`tests/ui.rs` 一行不改。
- 不另写 `Cargo.toml`：就在第 0 期的验证工程里（`spikes/p0-validation/Cargo.toml`，包名 `p0-validation`；依赖本来就从 workspace 取，`[dev-dependencies]` 里 `gpui-kit` 已开着 `test-support`），只加一个 `[[bin]] name = "editable-grid"`。这个工程本来就不继承 workspace 的 `unsafe_code = "forbid"`，`unsafe` 只许在它现成的 `src/win.rs`（`AGENTS.md` 第 3 节的例外只点了这一个工程）——**本次一行不新增**：截图用 `win::capture_window`（`src/win.rs:32`），取窗口句柄用 `win::hwnd_of`（`:21`），往输入框投字符用 `win::post_chars`（`:102`）。
- 程序：一个独立的小程序，弹真实窗口，里面是一张 **30 行 × 27 列**的编造数据表（总纲 WP0）：列的样子照 2.1.2——前四列固定（工号、姓名、部门、一个开关列），其余 23 列里只读列和可编辑列穿插，多出的 3 列当作"使用者后加的项目"；数据全是编的（工号 `S0001` 起，姓名"某一"到"某三十"，金额随意）。单表一页，不接数据库，改动只记在内存里，确认一批时在窗口底部的状态行写"已提交 N 格"——页面怎么接服务层不在小验证里。
- **不重做第 0 期已经验证过的**：双击进入编辑、回车保存并下移一行、焦点离开也保存、Ctrl+V 整块粘贴（`docs/p0-validation.md:112-120`；代码 `spikes/p0-validation/src/app.rs:552-683`，无头测试 `spikes/p0-validation/tests/ui.rs:75-135`）。那段逻辑长在 `ValidationApp` 上（`begin_edit`、`paste_from_clipboard` 是它自己的方法，`spikes/p0-validation/src/app.rs:594`、`:642`），而 `app.rs` 一行不改，所以新的表格页另起一个 `EditableApp`（`src/editable.rs`），把那一段照搬过来当起点；同一个工程里能直接调用的（`win::capture_window`、`win::post_chars`，`src/win.rs:32`、`:102`；`tests/ui.rs` 的无头测试搭法）直接调用。
- **本次新补的**：Tab / Shift+Tab 跳格、粘贴预览、撤销重做、固定列和横向滚动、和一期 `table_fit::host` 同构的容器共存（见下面第二条）、无障碍编号、合计行的位置、编辑中滚动、中文输入法（人工）。
- **二进制怎么用**：`cargo run -p p0-validation --bin editable-grid` 弹真实窗口；带 `--shot <输出目录>` 时自己把几种状态各摆一次、每摆一次用 `win::capture_window` 落一张截图后退出——状态靠调 `EditableApp` 自己的方法摆（第 0 期自动巡航就是这么做的，`src/autopilot.rs:50` 的 `run`，它不投递鼠标消息），不移动使用者的指针、不占剪贴板、不投递任何鼠标消息（总纲 WP0 的"截图怎么拍"，第 2 轮修订：`win.rs` 里只有 `hwnd_of`、`capture_window`、`post_chars` 三个函数，要投递鼠标消息就得往里加函数，和"不新增 `unsafe`"冲突，所以明确选不投递；要往输入框送字用现成的 `post_chars`）。`autopilot.rs` 是 `p0-validation` 这个二进制的私有模块（`src/main.rs:14`），而且绑着 `ValidationApp`，新二进制不复用它，`--shot` 的几十行写在 `editable_main.rs` 里。
- **"和一期 `table_fit::host` 共存"在小验证里只能验到一半**：`table_fit::host` 是 `hr-ui` 里 `pub(crate)` 的函数（`crates/hr-ui/src/table_fit.rs:222`；`mod table_fit;` 没有公开，`crates/hr-ui/src/lib.rs:14`），而这个工程不依赖 `hr-ui`（`spikes/p0-validation/Cargo.toml` 的依赖里没有它），**调不到它**。总纲 WP0（第 2 轮修订）因此写成"容器的写法和一期'表格要有高度'的做法同构"：小验证里照它的做法在验证工程里包一层同构的容器（带唯一 `.id(..)`、撑满高度、排版之后按基准宽度的比例分列宽，写法见 `crates/hr-ui/src/table_fit.rs:222-263`），验证"可编辑表格放在这种容器里拿得到高度，固定列、横向滚动、编辑框都正常"；**真正的共存检查在 WP22 里做**——`crates/hr-ui/tests/editable_grid.rs` 的 `the_grid_gets_real_height_inside_table_fit_host`（6.2）把做好的组件放进真的 `table_fit::host` 里量高度。

### 4.2 要验证的事

| # | 验证什么 | 操作 | 期望 | 怎么测 | 做不出来会是什么样 |
|---|---|---|---|---|---|
| 1 | 单格编辑 | 双击可编辑的格；双击只读的格；打字后按 Esc | 可编辑的格变成输入框（编号唯一）、光标在框里、内容是原值；只读的格没有任何反应；Esc 恢复原值、保持选中、光标回到表格 | 无头：`begin_edit(行, 列)` 后 `find("…-cell-行-列").focused()`，同第 0 期 `tests/ui.rs:109-135`；只读格：`begin_edit` 后 `try_find` 是 `None`。双击本身只能由使用者人工在真实窗口里试（小验证不投递鼠标消息，自动截图覆盖不了双击，结论文档里写明；测试框架有没有模拟双击的接口**未核实**） | 只读格也进了编辑；Esc 把整张表的选择清掉、值却留着 |
| 2 | Tab / Enter 跳格 | 编辑中按 Tab、Shift+Tab、Enter；在行尾按 Tab；在最后一行最后一格按 Tab | Tab 确认并到右边下一个**可编辑**的格（跳过只读列），行尾转到下一行第一个可编辑格，最后一格之后结束编辑；Shift+Tab 反向；Enter 到下一行同一列；跳到的列被横向滚动遮住时自动滚进视野，固定列上的编辑框位置正确 | 无头：`window.press("tab")` 后读"正在编辑的格"（`window.press` 同第 0 期 `tests/ui.rs:95`、`:124`）；真实窗口：按 4.3 截图（跳格之后的状态由程序的方法摆出来） | Tab 被根节点的焦点遍历接走，焦点跳到别的控件、这一格没确认；或者按键上下文放在哪一层都接不到 Tab；跳过去的格在视野外 |
| 3 | 从 Excel 整块粘贴 | 选中一格，按 Ctrl+V（或点"粘贴"）；剪贴板里是 3 行 × 4 列的文本；再试起点落在只读格上、块超出右边界 | 先弹预览："将写入 12 格，跳过 2 格（只读或越界），有问题 1 格"，表里逐格列出原值、新值、问题；确认才写入，取消不写；起点是只读格时落到它右边第一个可编辑格；越界的部分丢弃 | 无头：`cx.update(|app| app.write_to_clipboard(ClipboardItem::new_string(文本)))` 后 `window.press("ctrl-v")`（第 0 期 `tests/ui.rs:82`、`:95`）；真实窗口：见 4.3 的"不占剪贴板"办法 | Ctrl+V 到不了表格（焦点不在表格上）；预览里的落点算错 |
| 4 | 撤销 / 重做 | 改一格、粘一块，各按 Ctrl+Z；再按 Ctrl+Y；栈空时按；编辑中按 Ctrl+Z | 每按一次撤销一批（单格一批、整块一批），回到原值；重做恢复；栈空时不动；编辑中是输入框自己的撤销，不动页面已提交的改动 | 无头：`window.press("ctrl-z")` / `("ctrl-y")` 后读表格里的值；真实窗口截图撤销前后 | Ctrl+Z 没反应，或者一次撤销了不止一批 |
| 5 | 固定列、横向滚动、表格高度 | 把窗口从 1366 × 768 拉到最大化；横向滚到最右边 | 前四列不动、其余列滚动，固定列和滚动列之间有一条分隔线；表格有真正的高度（不是只剩表头）；和 4.1 说的那层同构容器放在一起不出现"只剩表头"（真的 `table_fit::host` 在 WP22 的测试里验） | 无头：`cx.simulate_window_resize` 后画几帧，量 `table` 的高度（同一期 `crates/hr-ui/tests/shell.rs:700-732`、`crates/hr-ui/tests/table_heights.rs:50-71`）；真实窗口截图 | 表格缩成表头那么高；固定列跟着滚走 |
| 6 | 无障碍编号 | 模拟读屏软件接入后画几帧，其中一帧带着正在编辑的格 | 不 panic（编号不重复） | 无头：`VisualTestContext::simulate_accessibility_activation()`，同一期 `crates/hr-ui/tests/a11y_ids.rs:33-39` | 调试版 panic；套唯一编号的容器也解决不了 |
| 7 | 合计行的位置 | 表格下面单独画一行合计，横向滚动 | 合计行的每一格和上面的列对齐 | 真实窗口截图（滚动前后各一张） | 对不齐：表格的横向滚动偏移是组件库的私有状态，`TableState` 只公开看得见的列的范围（`组件库 src/table/state.rs:975`），拿不到像素偏移。对不齐就改成"合计作为表格的最后一行"（半粗、上边框） |
| 8 | 编辑中滚动 | 编辑某一格时把它横向滚出视野再滚回来；纵向滚走再滚回来 | 内容还在；按键仍然有效；或者明确变成"失焦确认"的规则 | 真实窗口：滚动位置由程序的方法摆好再截图（不投递拖动消息，总纲 8.7 意见 4）；亲手滚动、拖滚动条时焦点动不动只能人工试，滚轮消息会不会动焦点**未核实** | 值丢了，或者按键没有去处 |
| 9 | 中文输入法（人工） | 使用者在备注那样的文字格里用输入法打"工资补发"几个字 | 框里只有汉字，没有残留的拼音字母，没有重复的字；Tab 确认后内容正确 | 人工（`docs/p0-validation.md` 3.5 节的清单顺带做一遍，总纲 1.6 第 6 条） | 拼音漏进框里；输入法组合中按 Tab 把组合提交错了 |

第 1～4 项是总纲点名的四件事；第 5～7 项是同一个包的验收里写的；第 8、9 项是本分册补的。

### 4.3 怎样用真实窗口截图确认

- 做法同一期（`AGENTS.md` 第 10 节"真实窗口截图"）里"后台截图"的那一半：截图直接调同一个工程里 `src/win.rs` 的 `capture_window`（`PrintWindow` 后台截图，`:32`），窗口里的状态靠调 `EditableApp` 自己的方法摆（第 0 期自动巡航就是这么做的，`src/autopilot.rs:50` 的 `run`，`:59` 起全是 `update(cx, ..)` 调应用的方法）。**不投递任何鼠标消息**（总纲 WP0 的"截图怎么拍"，第 2 轮修订）：`win.rs` 里只有 `hwnd_of`（`:21`）、`capture_window`（`:32`）、`post_chars`（`:102`）三个函数，要投递鼠标消息就得往里加函数，和"不新增 `unsafe`"冲突，所以明确选不投递；要往输入框送字用现成的 `post_chars`。"双击进入编辑"在真实窗口里的样子只能由使用者人工试（和中文输入法一起），结论文档里写明"自动截图没有覆盖双击"。因此：

- **运行前告知使用者**（总纲 WP0 的验收、第六章）；截图过程**不投递任何鼠标消息，不移动使用者的指针、不占剪贴板**。粘贴这一项因此不能像第 0 期那样用 Excel 真复制（`spikes/p0-validation/tools/excel_copy_then_autopilot.ps1` 会占剪贴板）：小验证里内置一段 3 行 × 4 列的样例文本，窗口上放一个按钮"模拟粘贴（样例文本）"给人手点，`--shot` 时直接调同一个方法打开预览，截图拍的是预览对话框；真实读剪贴板的那一步由无头测试覆盖（4.2 第 3 项）。
- 截图放 `docs/screenshots/`，名字 `phase2-spike-*.png`。总纲要求至少两张（1366 × 768、最大化）；建议拍这五张（状态都由程序的方法摆出来；总纲要求的两张是第一张和第三张），每张要看的东西：

| 文件 | 场景 | 要看什么 |
|---|---|---|
| `phase2-spike-1366.png` | 1366 × 768，某一格正在编辑 | 表格有高度、画得出数据行；前四列固定；编辑框在格子里、大小和格子一致；白底和浅灰底分得清；底部状态行看得见 |
| `phase2-spike-1366-edit.png` | 同上，跳过几格之后（由程序的方法摆） | 高亮的当前格在正确的位置；底部说明行的文字没有被截断 |
| `phase2-spike-paste-preview.png` | 粘贴预览打开（`--shot` 自己调打开预览的方法） | 汇总一行放得下；预览表有高度；"确认写入"按钮在对话框里够得着 |
| `phase2-spike-maximized.png` | 最大化，横向滚到最右边（滚动位置由程序的方法摆） | 固定列还在左边；分隔线在；合计行和列对齐（4.2 第 7 项） |
| `phase2-spike-undo.png` | 程序先做一批改动再撤销之后 | 被撤销的格回到原值，状态行写"已撤销 1 格" |

- 拍完逐张和 4.2 的"期望"对，不符的记进 `grid-spike.md`。2560 宽的大图要按原始分辨率裁切再下结论（`AGENTS.md` 第 10 节）。

### 4.4 什么算做不出来、结论怎么写

- **做不出来**：4.2 的第 1～6 项里任何一项，按 3.1 的组合办法做不通，并且至少试过两种绕法（例如 Tab：按键上下文分别设在外层容器、`DataTable` 外再包一层、以及在编辑框的 `on_key_down` 里直接处理）都不行；或者第 8 项只能以"丢内容"或"丢按键"收场。只做到一半（例如 Tab 能跳但不跳过只读列）也算没做成，写清楚差在哪。
- **做出来了但手感不对**（第 9 项或使用者的主观判断）：算 A 不成立，选 B。
- `docs/phase2-dev/grid-spike.md` 要有：做成的清单、没做成的清单（每条写试过什么）、证据（测试名 + 截图名）、**采用 A 还是 B**、选 B 时附 3.3 那张草图和限制、给 WP22 的接口结论（哪些行为由组件库直接提供、哪些要项目自己补——按 3.1 的表逐行填"已证实 / 要自己写 / 做不到"）、合计行最终画在哪。结论必须来自真实运行和截图，不写"应该没问题"（总纲 5.2 对 WP0 的评审重点）。
- 小验证的验收命令（总纲 WP0 的验收，修订版）：`cargo test -p p0-validation --test editable_grid` 通过，逐条覆盖 4.2 第 1～6 项；原有的 `cargo test -p p0-validation` 照旧通过（`tests/ui.rs`、`tests/checks.rs` 不动）；两张真实窗口截图（1366 × 768、最大化；一张正在编辑一格、一张粘贴预览打开）放好，结论文档写完（写明"自动截图没有覆盖双击"）。第 7～9 项靠截图和人工。

## 五、对话框

约定：带表单的对话框都用 `support::form_dialog`（内容区限高、在对话框里滚动，底部"取消"在左、确认在右，`AGENTS.md` 第 11 节"保存在右下"）；内容是一个视图实体，页面留一个 `open_*: Option<Entity<..>>` 字段给测试往里填、读就地提示（同一期 `crates/hr-ui/src/pages/employees/actions.rs:83-86`）。带表格的对话框用 2.5 开头的做法（定高的内容区）。确认按钮不会自动关对话框：保存成不成功由调用方决定，有问题留在对话框里就地提示，成功才关（`crates/hr-ui/src/support.rs:259-262`）。不可逆操作的确认键是实心红（`.danger()`），并且对话框最上面单独一行警示（`widgets::warning_line`，`crates/hr-ui/src/widgets.rs:380-402`）。所有对话框里都**没有"删除"**，也没有"解除封账"。

出错说明的文字都说清"哪一项、为什么、怎么改"（`AGENTS.md` 第 11 节）；服务层给的文字直接用，界面不自己编原因。

### 5.1 新建工资月份（`period-form`，宽 560）

从空状态的 `payroll-create` 或标题行的 `payroll-new-month` 打开。

打开对话框时先调 `next_period_defaults()`（只读，三个预填值一次取回，总纲 3.6；服务分册 4.1 节）。它返回 `Err`（发薪日的两个参数只设了一个）时对话框打不开：在横幅的位置放一条错误样式的提示（编号 `payroll-banner-defaults-error`，做法同 2.1.3 的 `payroll-banner-calc-error`），文字是服务层给的（写明去工资规则里补哪一项），带按钮 `payroll-defaults-go-rules`（"去工资规则"）。之后使用者改了计划发放日期、又没改过税款所属期那一栏时，界面用领域层的 `TaxPeriod::of(新日期)` 让它跟着带出（8.2 第 8 条：这个函数施工时核对；领域层一时没有的话，保存时第三个参数传 `None`、由服务层按发放日期带出，只是对话框里那一栏在改日期之后不再跟着变）。

| 编号 | 说明 | 控件 | 必填 | 默认 | 校验与出错提示 |
|---|---|---|---|---|---|
| `period-month` | 工资月份 | 只读的输入框（`support::locked_text_field` 的样子，光标进得去、改不动）；只有库里**一个月份都没有**时才是可以改的年月栏（启用月不一定是当月，总纲 3.6） | — | `PeriodDefaults.month`：最后一个月份（含已作废的）加一个月——按"最后一个没作废的"算的话，最新月份刚作废时预填的就是那个作废的月份、一点保存就被"同一个月只能建一次"拒绝，所以总纲第 2 轮采纳了服务分册的读法（总纲 3.6、8.7）；库里一个月份都没有时是"今天"所在的月（技术上的默认值，使用者可以改；8.1 第 6 条已裁定） | 只在可以改时有：认不出："月份要写成 2027-01 这样的年月" |
| `period-pay-date` | 计划发放日期 | 日期栏 `support::date_field` | 是 | `PeriodDefaults.pay_date`：发薪日参数设置过时由服务层按 `pay_rule::default_pay_date` 带出；没设置过时是空的，留给人填 | 留空："请填写计划发放日期"；认不出："计划发放日期要写成 2027-02-05 这样的日期" |
| `period-tax-period` | 税款所属期 | 年月栏 `support::month_field` | 是 | `PeriodDefaults.tax_period`（服务层按 `TaxPeriod::of(计划发放日期)` 带出；发放日期是空时它也是空）；使用者改过之后就不再跟着变 | 认不出："税款所属期要写成 2027-02 这样的年月" |

- 说明行（`period-note`，次要色）："同一个月份只能建一次，也只能接在最后一个月份（2027-01）之后。名单按员工档案自动取；之后填手工项、点「计算」。计划发放日期填在这个月之前是不行的。"
- 按钮：取消、确认 `period-create`（"新建"，主按钮）。服务层拒绝时的两种报法（以服务层实际给的为准，服务分册 4.1 节）：带字段名的（计划发放日期认不出、早于这个月的 1 日）写到对应字段下面；其余的（同月已经建过——作废过的月份也不能重建；新建的月份要在 ×× 月之后，过去的月份不补建）写在表单最下面（`period-problem`，红字）。
- 成功：关对话框、切到新的月份、重新取数，弹通知"已新建 2027 年 2 月工资表：名单 34 人，计划 2027-02-05 发放，税款所属期 2027-02"（名单人数取重新取到的 `PayPeriodView.member_count`；日志由服务层记）。
- 调的是 `create_period(month, pay_date, Some(税款所属期))`：税款所属期随表单一起交给使用者核对，保存时把表单里看到的那个作为第三个参数传进去（使用者改过的话就不是发放日期所在的月了，服务层允许，总纲 3.1.4）。月份只有库里一个月份都没有时可以改（见上表）；之后都是只读的、服务层给的那个下一个月份——服务层允许跳着建（总纲 3.6 的 `create_period` 只要求晚于最后一个月），界面不提供跳月，免得误建出一个没人发工资的月份；确实需要时再提给评审。
- 编辑中的月份**没有**改计划发放日期的入口（总纲 1.2 定了第 1 步不做，8.1 第 19 条已裁定）：日期在新建时填、封账时还能改（5.6），中间不改。

### 5.2 本月不计发的原因（`off-form`，宽 560）

在表格"本月计发"一列把开关关掉时弹出（`Switch` 的 `on_click`）。开关是受控的：画成开还是关跟着数据里的 `PayLineView.included` 走，确认之前库里没变，所以取消之后它自然还是开着的，不用额外"弹回"。把开关打开不弹框，直接调 `set_included(月份, 人, true, "", "")`，弹通知"已恢复某某本月的计发"。

| 编号 | 说明 | 控件 | 必填 | 校验与出错提示 |
|---|---|---|---|---|
| `off-reason` | 不计发的原因 | `Choice`（字典「不计发原因」的取值：借调、停薪留职、长期病假、入职当月缓发、其他……`service.dict_options`） | 是 | 停在"请选择"："请选择不计发的原因"（`off-reason-problem`） |
| `off-note` | 补充说明 | `Textarea` | 否 | |

- 最上面一行说明（`widgets::warning_line("off-warning", ..)`；关掉可以随时恢复，但会让这个人当月没有工资，所以按警示画）："关掉后，某某本月不计算、不导出，档案里的状态不变；可以随时打开恢复计发。"下面两句一样重："社保的个人部分这个月从哪里收，请另外记在补充说明里。"（二期方案 5.5、问题 23 是待答复的口径）、"这次操作（含原因）会记进操作日志。"
- 按钮：取消、确认 `off-confirm`（"确认不计发"，主按钮——可逆，不用红色）。
- 成功：关对话框，这一行变灰、开关变成关着的样子，开关的悬停提示变成"本月不计发：借调。点一下恢复计发"，通知"某某本月不计发（借调）"。

### 5.3 一次性发放、补发、补扣（`adjustment.rs`）

两个对话框：先开清单，再从清单里新增。

**(a) 清单 `adjust-list`**（带表格的对话框，宽 920，内容区高 420）：标题行右边 `adjust-add`（"新增…"，主按钮），下面是这个月已登记的记录（`adjustments(月份)` 返回的 `AdjustmentRow`，带着工号、姓名——修订版，总纲 3.6；新的在前）：

| 键 | 列名 | 基准宽度 | 内容 |
|---|---|---|---|
| `employee_no` / `name` | 工号 / 姓名 | 92 / 80 | |
| `kind` | 种类 | 100 | 一次性发放 / 补发 / 补扣 / 税款差额 |
| `amount` | 金额 | 130 | 右对齐；补扣、税款差额里的"补收少扣的税款"显示负数 |
| `tax_method` | 计税方式 | 120 | 并入当月 / 不计税（名称由服务层给） |
| `category` | 名目 | 170 | 不计税时的名目：退票重发 / 退还多扣的税款 / 补收少扣的税款 / 补扣欠扣 |
| `reason` | 原因 | 220 | |
| `origin` | 原月份 | 100 | 补发、补扣、税款差额关联的原月份（税款差额的原月份一定是已封账的月份） |
| `status` | 状态 | 90 | 柔和标签：有效 / 已作废 |

空的时候表格位置写"这个月还没有登记一次性发放或补差。"。底部：左边 `adjust-edit`（"修改…"，次要，要选中一条；打开下面的同一个表单，种类、金额、计税方式、名目、原月份、两个勾选、原因都带原值，**人员一栏锁定成这一条的那一个人**——只能改这一笔的内容，不能换成别人、也不能加人；保存仍调 `save_adjustment`，带着记录的编号就是修改）、`adjust-void`（"作废…"，`quiet_danger_button`，要选中一条），右边 `dialog-close`（"关闭"）。作废走 `ReasonForm::new` 加红色确认（`adjust-void-confirm`，"确认作废"）：影响范围第一条"作废后这个人的个税、实发按去掉这笔以后的数重算。"、"已封账月份里的记录不能作废。"、"这次作废（含原因）会记进操作日志。"

**(b) 表单 `adjust-form`**（`support::form_dialog`，宽 720，`Form::new().columns(2)`）。**人员可以选多个**（交叉评审第 1 轮的意见）：几十个人发同一笔（过节费、每人一样的高温补贴）时，选一次人、填一次金额就全登记了；每人金额不一样的（年终奖按考核）还是一个人一次。

| 编号 | 说明 | 控件 | 必填 | 什么时候出现 / 说明 | 校验与出错提示 |
|---|---|---|---|---|---|
| `adjust-kind` | 种类 | `Choice`：一次性发放 / 补发 / 补扣 / 税款差额 | 是 | 默认"一次性发放"。"税款差额"是修订版加的种类（补充口径 C，总纲 3.1.7、3.6）：封账之后才发现的税额差异，挂在编辑中的月份上、关联已封账的原月份，钱进实发工资，以后各期算累计时跟着扣缴端的数走 | — |
| `adjust-people` | 人员 | 可搜索的**多选**框：组件库的 `Combobox`（`ComboboxState::new(..).multiple(true).searchable(true)`，`组件库 src/combobox.rs:150`、`:301`、`:307`；一期没有用过它，第一次用要截图，8.2 第 18 条）。选项是这个月名单里计发的人，"姓名（工号）· 部门"，数据源同一期选人下拉的 `Vec<String>`（`crates/hr-ui/src/pages/status_change.rs:65`，`组件库 src/searchable_list/vec.rs:47`）；点一个人是勾上或取消，下拉不关，按 Esc 或点外面才关（`combobox.rs:297-300`）。框里只显示一行"已选 N 人：某一、某二、某三…"——组件库的触发框本来就是单行裁切的（`overflow_hidden` 加 `whitespace_nowrap`，`combobox.rs:1056-1075`），选了三十个人也不会把表单撑高；完整名单展开下拉看（选中的带对勾）。下拉底部的脚（`Combobox::footer(..)`，`combobox.rs:901-908`）放两个文字按钮：`adjust-people-select-all`（"全选筛选出来的人"——先在搜索框里输部门名之类的字筛一遍，再一点全选）、`adjust-people-clear`（"清空"）。这个字段要新写一个 `support::pick_many_field`（照 `pick_field` 的样子，`crates/hr-ui/src/support.rs:589`，里面换成 `Combobox`）；`support.rs` 由 WP20 → WP21 → WP26 接力修改，这个字段归 WP26、写在 `support.rs` 里（总纲 4.2，修订版；8.1 第 25 条已裁定） | 至少一人 | 新增时一个都没选 | 一个都没选："请选择人员，至少一人"（`adjust-people-problem`）；选的人里有被服务层拒绝的，见下面"整批登记" |
| `adjust-amount` | 金额（元） | 输入框 | 是 | 说明随种类和名目变，填的都是**正数**："补扣多少，填正数"；税款差额的名目是"补收少扣的税款"时是"补收多少，填正数"，是"退还多扣的税款"时是"退还多少"。提交时界面把"钱要从工资里扣回来"的两种换成负数再交给服务层——补扣，和税款差额里的"补收少扣的税款"；契约（总纲 3.1.7、3.6）和服务分册（4.6 节：补发为正、补扣为负、一次性发放不能为 0；税款差额退还多扣为正、补收少扣为负）都只按符号校验，所以取负只能由提交的一方做，总纲 1.5 第 11 条定在界面（8.1 第 8 条已裁定） | 不是金额："金额要填数字，例如 1500.00"；不大于 0："金额要大于 0" |
| `adjust-tax-method` | 计税方式 | `Choice`：并入当月 / 不计税 | 是 | 默认"并入当月"。"单独计税"在默认口径下不提供（问题 2），所以不画成一个灰的选项。种类是"税款差额"时**固定"不计税"**：画成一行只读的说明"税款差额不计税"，下拉不画（总纲 3.6） | "请选择计税方式" |
| `adjust-category` | 名目 | `Choice`：退票重发 / 退还多扣的税款 / 补收少扣的税款 / 补扣欠扣 | 计税方式是"不计税"时必填 | 只在计税方式是"不计税"时出现（含税款差额）。种类是"税款差额"时只有"退还多扣的税款""补收少扣的税款"两个可选——名目要和金额的符号对得上（总纲 3.6） | "选了「不计税」，请选一个名目" |
| `adjust-origin` | 原月份 | `Choice`：这个月之前的各个月份（已封账的也列）；种类是"税款差额"时只列**已封账**的月份 | 补发、补扣、税款差额必填 | 一次性发放不画。税款差额关联的一定是已封账的月份（封账之后才发现的差异，总纲补充口径 C）；编辑中的月份由服务层拒绝 | "补发、补扣要关联原来的月份"；税款差额："税款差额要关联一个已封账的月份；这个月自己的差异在税额核对里处理"（服务分册 4.6 节） |
| `adjust-in-gross` | 计入应发工资 | `Checkbox` | 否 | 默认不勾。说明："一次性发放和补发补扣默认不计入应发工资，只进个税的累计收入；要计入才勾"（默认口径问题 2、二期方案 5.3）。计税方式是"不计税"时**不画**（不计税的款项不进应发，服务层一律写 0，总纲 3.6） | — |
| `adjust-in-union` | 计入工会经费基数 | `Checkbox` | 否 | 默认不勾；计税方式是"不计税"时不画（同上，服务层一律写 0） | — |
| `adjust-reason` | 原因 | `Textarea` | 是 | 记进操作日志；四种种类都必填 | "请填写原因，原因会记进操作日志" |

- 字段的说明随"种类""计税方式"变：在 `render` 里现算、clone 进闭包，不在构造时定死（`AGENTS.md` 第 10 节"字段下面会变的说明文字"）；"名目""原月份"两项显示或隐藏靠 `Form` 的子元素按条件加（`.child(..)` 不接受 `Option`，有值才去 `.child`）。
- 金额、计税方式、名目、原月份、两个勾选、原因，对选中的每个人**都一样**。最下面的说明（`adjust-note`，次要色，在 `render` 里现算）："将给 N 人各登记一笔同样的一次性发放。登记后每个人的代扣个人所得税、实发工资按新的数重算。"只选一个人时前半句不写。种类是"税款差额"时换成："将在本月给 N 人各记一笔税款差额（关联 ×××× 年 × 月）：钱进本月的实发工资；以后各期算个税累计时按这笔差额更正原月份的已预扣税额（补充口径 C）。"（不写金额。）
- 按钮：取消、确认 `adjust-save`（"登记"，主按钮；后台登记期间禁用并画 `Spinner`）。
- **整批登记**（总纲 3.6 的 `save_adjustments`，修订版加的用例；起草时契约里只有登记一个人的 `save_adjustment`，8.1 第 25 条已裁定）：点"登记"时把这一笔的共同内容拼成 `AdjustmentTemplate { kind, amount_cents, tax_method, category, in_gross, in_union_base, reason, origin_period_id }`（金额已经按上面的规矩换成带符号的数），调 `save_adjustments(月份, &模板, &选中的人的 EmployeeId 列表)`——放后台线程，期间按钮禁用并画 `Spinner`。服务层在**一个事务**里按 `save_adjustment` 同样的顺序逐人校验，全部通过才写入、只重算一遍整月、记一条日志（"哪个月、给某某等 N 人登记了同样的一笔（种类、计税方式），关联哪个月；原因"，总纲 3.6）。只选一个人时也走这一个用例（列表里只有一个），不再另调 `save_adjustment`——它只在清单里"修改…"一条记录时用。
- **有人被拒就整批不写**：任何一个人没通过校验（例如"某不在 2027-01 的名单里或本月不计发，补差要挂在计发的人名下"；税款差额选"退还多扣的税款"时，金额超过原月份那个人的"存下的 R − 已经登记的税款差额"也是这样——服务层的文字写明那个月实际扣了多少、最多还能退多少，照原样显示；总纲 3.6 第 2 轮修订），服务层一条都不写，返回 `AppError::Issues`，每条的 `field` 是那个人的工号、文字是拒绝的原因（总纲 3.6）。对话框不关，这些人被标出来：下拉框下面（`adjust-people-problem`）逐条写"某（工号）：……"（文字是服务层给的，本来就带着"某某（工号）："；界面拿 `field` 里的工号对出是选中里的哪一个人，好把他从选中里去掉），同时把他们从选中里去掉，其余的人仍选着；前面加一句"这些人没有登记，其余的人也都还没有登记（一次登记要么全部写入、要么一条不写）。"改好（或把这个人去掉）再点一次"登记"就登记剩下的。全部通过：两个对话框都关、表格重取，通知"已给 N 人登记一次性发放（并入当月）"（一个人时照旧写"已登记某某的补发，关联 2026-12"；都不写金额）。表单本身的问题（金额不是数字、没选名目、没填原因）仍在点"登记"之前就拦下，`Issues` 按字段写到下面（`adjust-*-problem`），光标跳到第一个出错的字段。
- **从文件导入一次性发放**第 1 步不做（七、17；总纲 1.2 也定了不做）：每人金额不同时从文件来才有意义，那要先定文件格式（工号、姓名、种类、金额、计税方式、名目、原月份、原因），契约里也没有预览和写入用例；整批同一笔的用多选登记就够，真需要时照 2.5 的向导再加。
- 一次登记的记录在清单里挨着（按登记先后）；作废仍然一条一条来（每条填原因），"整批作废"同样第 1 步不做（七、17）。
- 作废后重算，R 和 V 恢复（总纲 WP15 的验收；界面只负责重取）。

### 5.4 实发为负的处理说明（`negative-form`，带表格的对话框，宽 760，内容区高 360）

从横幅的"去处理"（`payroll-negative-open`）打开。上面是这个月实发为负的行——`PayrollView.warnings` 里 `kind` 是 `WarningKind::NegativeNet` 的那些（服务分册 3.6 节的 `PayWarningView` 带着工号、姓名、`net_cents`、已填的 `negative_note`）：

| 键 | 列名 | 基准宽度 | 内容 |
|---|---|---|---|
| `employee_no` / `name` | 工号 / 姓名 | 92 / 80 | |
| `net_pay` | 实发工资 | 130 | 右对齐、红字（`net_cents`） |
| `note` | 处理说明 | 300 | 已填的说明（`negative_note`）；没填是"—"，整行警示色 |

选中一行，下面是这一行的处理说明（`Textarea`，编号 `negative-note`，宽铺满、高 76px）和按钮 `negative-save`（"保存说明"，主按钮）→ `set_negative_note(月份, 人, 说明)`。说明留空就点保存："请写明是怎么处理的，说明会记进操作日志"（`negative-note-problem`）。

表格上面的说明行（`negative-hint`，警示色的 `widgets::hint_line`）："实发为负的行处理之前不能封账。办法二选一：① 把负数记成一笔欠扣，在下个月登记一笔不计税的补扣（「一次性发放…」→ 补扣 → 不计税 → 补扣欠扣）；② 在这里写明手工处理的办法。"（二期方案 5.6；默认口径问题 13）

### 5.5 税额核对（`tax_check.rs`，对话框 `taxcheck`，带表格的对话框，宽 1100）

从标题行的 `payroll-tax-check` 或横幅的"去核对"打开；已封账的月份只读查看（不画录入和修改的按钮）。数据是 `tax_check(月份)` 的 `TaxCheckView`。

```text
┌ 税额核对 —— 2027 年 1 月工资表 ────────────────────────────────────────────────────────┐
│ 税款所属期 2027-02 · 共 34 人 · 已录入扣缴端税额 30 人 · 还有 4 处差异没处理           │
│ ⓘ 这个税款所属期里还有 2026-12 工资表：两份合并计税，扣缴端的数录在后一笔上            │
│ ☐ 只看有差异的行            [手工录入…] [从文件导入…] [按扣缴端的数改 R…] [恢复系统数] │
│ ┌──────┬────┬────────────┬────────────┬────────────┬────────────┬────────┐             │
│ │工号  │姓名│系统数      │生效的 R    │扣缴端数    │差额        │状态    │             │
│ │S0002 │某乙│325.00      │325.00      │325.00      │0.00        │一致    │             │
│ │S0003 │某丙│412.36      │412.36      │405.00      │-7.36       │有差异  │             │
│ └──────┴────┴────────────┴────────────┴────────────┴────────────┴────────┘             │
│ 有差异的：先到「个税资料」补录扣除等输入，回来点「计算」重算；仍有差异的用             │
│ 「按扣缴端的数改 R」（要确认、记日志）。                                  [去个税资料] │
│                                                                                 [关闭] │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

- 汇总行 `taxcheck-summary`：文字如上（`rows` 里 `agent_cents` 有值的人数、`unresolved`）。
- 同一税款所属期多份工资表的说明 `taxcheck-siblings`（`Alert::info`）：`siblings` 是同一税款所属期里工资月份排在本月**之前**的月份（服务分册 4.7 节），不为空时出现："这个税款所属期里还有 ×× 工资表：几份合并计税，本月的三列是这几份合起来的数。"本月**后面**还有同一期的月份时（本月不是这一期的最后一笔）另起一句："扣缴端的数录在后一笔（××）上，本月只看自己的数，不能录入、也不能按扣缴端的数改 R。"——这时录入、导入、改 R 三个按钮都禁用（服务层的 `set_agent_tax` / `apply_agent_tax` 都要求本月是这一期的最后一笔）。
- 工具行：勾选框 `taxcheck-only-diff`（"只看有差异的行"）；按钮 `taxcheck-enter`（"手工录入…"，次要）、`taxcheck-import`（"从文件导入…"，次要）、`taxcheck-apply`（"按扣缴端的数改 R…"，`quiet_danger_button`；选中的行里有"有差异"的才能点，并且同一期排在前面的月份都已封账——没封账时禁用，停上去写服务层的那句"同一税款所属期的 ×× 月还没有封账，先封账它，再按扣缴端的数改 R"）、`taxcheck-restore`（"恢复系统数"，次要；选中的行是"已按扣缴端改"的才能点）。已封账的月份这四个按钮都不画（只读查看）。
- 表 `taxcheck-table`（`grid::new_table`，可选行）：

| 键 | 列名 | 基准宽度 | 对齐 | 内容 |
|---|---|---|---|---|
| `employee_no` / `name` | 工号 / 姓名 | 92 / 80 | 左 | |
| `system_cents` | 系统数 | 130 | 右 | 系统算的数（`system_cents`） |
| `stored_cents` | 生效的 R | 130 | 右 | 现在表里的数（改过之后和系统数不同） |
| `agent_cents` | 扣缴端数 | 130 | 右 | 没录入是"—" |
| `diff_cents` | 差额 | 130 | 右 | 扣缴端数 − 生效的 R；不为 0 用警示色 |
| 状态（由界面按 `diff_cents`、`overridden`、`agent_cents` 判类别） | 状态 | 150 | 左 | 柔和标签：一致（成功）/ 有差异（警示，实心）/ 已按扣缴端改（中性，后跟铅笔小图标）/ 未录入（中性） |

- 底部说明 `taxcheck-note`（次要色）和跳转按钮 `taxcheck-go-taxdata`（"去个税资料"，文字按钮，经 `Navigator` 切页面）；最右 `dialog-close`（"关闭"）。
- **手工录入**（嵌套对话框 `agenttax-form`，`support::form_dialog`，宽 560）：`agenttax-person`（"人员"，可搜索的下拉：这个月计发的人，默认停在核对表里选中的那个人）、`agenttax-amount`（"扣缴端算出的本期税额（元）"，输入框，必填；认不出："金额要填数字，例如 325.00"；负数："税额不能是负数"）、说明行"同一税款所属期有几份工资表时，数录在后一笔上"。按钮：取消、`agenttax-save`（"保存并录下一人"，主按钮：保存后人员跳到下一个计发、还没录的人，金额框清空）、`agenttax-save-close`（"保存"，次要：保存后关掉）。保存调 `set_agent_tax(月份, &[(人, 分)], Typed)`；录完的人状态立刻变。服务层拒绝时文字原样显示在表单最下面（`agenttax-problem`）。
- **从文件导入**：`taxcheck-import` → `support::pick_files(false)` → `preview_agent_tax_import(月份, 路径)` → 预览对话框 `agenttax-import`（带表格的对话框，版面同 2.5 开头的做法，宽 920）。数据是 `AgentTaxImportPreview`（服务分册 3.6 节）：汇总行"可写入 N 人 · 跳过 N 行（提醒）· 税额不是数字或为负 N 行（错误）"；下面一张表 `agenttax-import-rows`（行号、工号、姓名、本期税额、结果），先列可写入的行（`rows`，结果"可写入"，中性），再列不写入的行，颜色分两级（修订版，服务分册 4.9 节）：**提醒**（橙色）——工号重复（`duplicate_numbers`，只取第一次出现的）、姓名和工号不一致（`name_mismatches`，以工号为准）、**工号不在名单里或本月不计发（`unmatched`，提醒并跳过，不算错误**——扣缴端导出的文件里常有这个月没发工资的人，不是文件的错）；**错误**（红色）——税额不是数字或为负（`bad_amounts`，只有这一类让 `has_errors` 为真）。提醒和错误的行只带行号和工号（或原文），姓名、税额两格写"—"，要核对内容回文件里看那一行。→ `agenttax-import-confirm`（"确认导入"）：`has_errors` 时禁用——有错误的行时服务层连备份都不做、什么都不写；能点时 → `apply_agent_tax_import(月份, 路径)`（服务层先自动备份）只写 `rows` 里的行，跳过的不写 → 通知"已导入 N 人的扣缴端税额，跳过 N 人"，核对表重取（日志由服务层记："录入 … 的扣缴端税额：a 人（从文件 ××.xlsx 导入；跳过 b 人：不在名单里或本月不计发）"）。文件格式（工号、姓名、本期税额三列）等经办人给样例，**未核实**（总纲问题 24）。
- **按扣缴端的数改 R**：`taxcheck-apply` → `support::confirm("按扣缴端的数改 R", 影响范围, "确认修改", true, ..)`（确认键是实心红）。影响范围第一条是警示："改过之后这一格不再是系统算的数：扣款合计、税后工资、工会经费、实发都按改过的数重算；封账以后发现不对，只能在之后的月份补发或补扣。"其余："将把以下 N 人的「代扣个人所得税」改成扣缴端的数：某某、某某……等 N 人。"（最多列 5 个名字）、"系统数留着，随时可以在这里恢复；这次修改记进操作日志。"确认后 `apply_agent_tax(月份, &ids)`，表格重取：状态变"已按扣缴端改"，工资表里对应的格出现铅笔记号。
- **恢复系统数**：`taxcheck-restore` → `support::confirm("恢复系统计算的数", 影响范围, "确认恢复", false, ..)`（不用红色）：影响范围："将把 N 人的「代扣个人所得税」恢复成系统计算的数，实发按它重算。"、"这次修改记进操作日志。"确认后逐人 `clear_override(月份, 人, "income_tax")`，弹通知"已把 N 人的个人所得税恢复成系统计算的数"（服务分册 4.0 节建议这一步要说明实发会变）。

### 5.6 封账确认（`close_dialogs.rs`，对话框 `close-form`，宽 720）

从标题行的 `payroll-close` 打开。打开时先做 `close_check(月份)`（它是把整月干跑一遍计算，放后台做；做完之前对话框里只有一行"正在核对…"加 `Spinner`，确认键禁用）。做完后从上到下：

1. **警示行**（`widgets::warning_line("close-warning", ..)`）："封账后这个月的工资表、名单、补差记录都不能再改，也没有「解除封账」；发现错误只能在之后的月份补发或补扣。"（二期方案 5.6；默认口径问题 14、28）
2. **事实**（`DescriptionList`，编号 `close-facts`，两栏）：工资月份、税款所属期、人数（"本月：名单 34 人，其中计发 32 人；上个月：名单 34 人，其中计发 31 人"——取 `CloseCheck.this_month` 和 `previous` 的 `member_count` / `included_count`，修订版；没有可对比的上个月时只写本月）、计划发放日期、上次计算的时间、封账人（当前操作人）。上个月还在编辑中时（`CloseCheck.previous` 的 `status` 是编辑中——`MonthTotals.status`，总纲 3.6 第 2 轮修订），人数那一行的后面加一句橙色的提醒（编号 `close-previous-open`，样子同 `widgets::hint_line`）："上个月还没封账，数字还会变。"——并排的两栏照常显示，不因为上个月没封账就不给对比（总纲 WP24 的验收）。有不计发的人时多一行（编号 `close-not-included`）："不计发 2 人：某（借调）、某（入职当月缓发）"——`PayrollView.lines` 里 `included` 为假的行，括号里是 `off_reason`（服务层翻好的原因名称，总纲 3.6；8.1 第 26 条已裁定），超过 5 个只列 5 个再写"等 N 人"。这是"本月计发"那一格不放原因文字之后，使用者不用回到表格里逐个停上去就能看到全部原因的地方（2.1.2）。
3. **本月和上个月并排的合计**（编号 `close-totals`；**不用组件库的表格**——这个对话框是 `form_dialog`，内容区限高滚动，表格放进去拿不到高度（`AGENTS.md` 第 10 节"要占满可用高度的表格不能包"），所以每一项画成一行四栏的文字：项目、本月、上个月、变化）。数据是 `CloseCheck.changes` 里的 `TotalChangeRow`（修订版，总纲 3.6：`item_label`、`this_cents`、`last_cents`、`change_cents`、`change_ratio`、`notable`），顺序照服务层给的（应发工资、代扣代缴社保公积金合计、代扣个人所得税、扣款合计、代扣工会经费、实发工资）：本月 = `this_cents`（千分位、两位小数）；上个月 = `last_cents`；变化 = `change_cents`（带正负号）后面跟服务层算好的比例文字 `change_ratio`（百分数、保留一位小数；上个月这一项是 0 时没有比例，写"—"）；上个月没有这一项（`last_cents` 为空）时后两栏写"上月无"。**"变化大"标黄**（二期方案第 4 章的功能清单）：`notable` 为真的行整行用警示色的浅底加警示色文字（橙色 = 提醒，`AGENTS.md` 第 11 节；柔和样式，不铺实心色块），行首一个 `IconName::TriangleAlert` 小图标。这一块下面的说明（`close-totals-note`，次要色）："标黄的行本月比上个月的变化不小于「工资规则 › 封账对比时"变化大"的阈值」（`pay.close_change_ratio`）。**阈值文字的取法**：`CloseCheck` 里没有这个值，界面打开对话框时从 `pay_rules()` 里取这个键的 `PayRuleView`，在 `versions`（没作废的各版）里挑生效月份不晚于本月的最后一版，把它的 `value_text` 原样写进句子（如 0.10）；一版都没有时用 `reference`（0.10）——和服务层 `resolve` 对这个键的规矩一样（没有版本时取参考值，总纲 8.7 意见 3）。不用 `current`：它是按"今天"所在的月份取的，本月的版本可能不同。这只是取一个参数的现成值来显示；比例和标记都是服务层算的，界面不做任何计算。`CloseCheck.previous` 为空（上个月不存在或已作废）时不画"上个月""变化"两栏，说明里换成一句"上个月没有可对比的工资表"。
4. **实发为负的行**（编号 `close-negative`，`CloseCheck.negative_rows`，填没填说明的都在）：一行一条："某（工号）：−××.××，已写处理说明" / "某（工号）：−××.××，还没写处理说明"（后半句警示色）。没有这样的行时这一块不画。
5. **拦住的原因**（`close-blockers`）：`CloseCheck.blockers` 每一条一行，样子同 `widgets::problem_line`，编号 `close-blocker-{序号}`，文字是服务层给的（服务分册 4.8 节按顺序查，总纲 3.6；修订版补全为八条）：① 还没计算过；② 计算之后又改了输入；③ 有人算不出来；④ 税额核对有未处理的差异；⑤ 有 N 人没有录入扣缴端税额（只在本月是它的税款所属期里最后一笔时才查）；⑥ 实发为负又没填说明；⑦ 和本月同一个税款所属期、工资月份排在前面的月份还没封账；⑧ 本纳税年度里税款所属期在前的月份还在编辑中（⑦⑧ 是补充口径 D：个税按税款所属期先后累计、只认已封账的月份，排在前面的月份没封账，本月装配累计时就少了那一期，封了之后本月存的数就是错的，而且改不回来）。**确认键什么时候能点**：`blockers` 里只有一条、这一条就是"有 N 人没有录入扣缴端税额"（`without_agent_tax > 0`；服务层对这一种只发一条，所以"`blockers` 只有一条且 `without_agent_tax > 0`"就认得出它，不用去匹配文字），并且下面的封账说明已经写了——这时确认键可以点，点下去 `close_period` 会再查一遍（说明非空时它不再把这一条当拦住的原因，服务分册 4.8 节）；这一条后面跟一句怎么解开："确实拿不到扣缴端的数，就在封账说明里写明原因。"其余任何一条在，确认键都是灰的，按原因里的提示去改：①② 去计算（关掉对话框点"计算"），③ 去补薪酬标准或重新取名单，④ 去税额核对，⑥ 去处理实发为负的行，⑦⑧ 只能先去封那几个月——`CloseCheck.must_close_first`（⑦⑧ 涉及的月份，从小到大、去重；没有就是空的，总纲 3.6 第 2 轮修订）不为空时，拦住的原因下面多一排按钮 `close-go-{YYYY-MM}`（"去封 2026-12"）：点了关掉这个对话框、页面切到那个月份（同工具行的月份栏切过去），封账按钮就在标题行上；不止一个时都列出来，最早的那个是主按钮（同期的几笔要按工资月份的先后封）；旁边一句说明（`close-go-note`，次要色）："封完之后回到本月，重新点「封账…」核对。"这排按钮做不做由本分册定——做，省得使用者对着原因里的月份自己去找（8.1 第 29 条）。
6. **字段**（`Form::new().columns(2)`）：

| 编号 | 说明 | 控件 | 必填 | 说明 | 校验与出错提示 |
|---|---|---|---|---|---|
| `close-pay-date` | 计划发放日期 | 日期栏 | 是 | 默认是月份上记的计划发放日期，可以改；封账时填的这个才是定稿（服务分册 4.8 节） | "请填写计划发放日期"；认不出的写法同 5.1 |
| `close-note` | 封账说明 | `Textarea` | 有人没录入扣缴端税额（`without_agent_tax > 0`）时必填 | 说明下面写："确实没法在封账前拿到扣缴端的数时，在这里写明原因（例如扣缴端导不出）；事后核对出来的差异，在之后的月份做补发或补扣——其中税额的差异记成一笔"税款差额"（总纲补充口径 C）。" | 该填而没填（点了确认封账才查）："有 N 人没有扣缴端的数，请写明原因才能封账" |

7. 按钮：取消（`dialog-cancel`）、重新核对（`close-recheck`，次要：到别处改过东西回来刷新这一屏）、确认封账（`close-confirm`，**实心红** `.danger()`；能不能点按第 5 块的规矩）。

点"确认封账"调 `close_period(月份, 发放日期, 说明)`：成功就关对话框、重新取数——页面变成已封账的只读样子，页头写明"已于某日由某人封账…"，弹通知"已封账 2027 年 1 月工资表：名单 34 人，计发 32 人，计划 2027-02-05 发放"；返回的 `CloseReport.tax_period_matches_pay_date` 为假时再弹一条提醒通知"税款所属期和发放日期不在同一个月，请核对"（服务分册 3.6 节、4.8 节）；返回 `AppError::Issues`（每条的 `field` 都是 `"close"`，服务层又查了一遍拦住的原因）就把它们添进第 5 块、对话框不关；别的错误写在表单最下面。

服务分册 4.11 节写的是"封账用 `support::confirm` 加 `impact_block`"。这个确认框要填发放日期和封账说明，`support::confirm` 里放不下输入框，所以本分册用 `support::form_dialog` 加自己拼的内容；列人数、合计、拦住原因的那几块照 `impact_block` 的样子逐条列（`crates/hr-ui/src/support.rs:158`），红色确认键的规矩不变。

### 5.7 更正实际发放日期（`paydate-form`，宽 560）

已封账的月份才有（`payroll-correct-date`）。

| 编号 | 说明 | 控件 | 必填 | 说明 |
|---|---|---|---|---|
| `paydate-planned` | 计划发放日期 | 只读的输入框 | — | |
| `paydate-actual` | 实际发放日期 | 日期栏 | 是 | "请填写实际发放日期"；认不出的写法同 5.1 |

- 说明行（`paydate-note`）：填的当时就算出来——"更正后税款所属期：2027-03（原 2027-02）。金额不变、不重算；归期变了会影响个税的累计，差额在之后的月份退还或补收。"归期没变时后半句不写。算"更正后税款所属期"用领域层的 `TaxPeriod::of(实际日期)`，这是取归属，不是业务计算。
- 按钮：取消、确认 `paydate-confirm`（"确认更正"；归期会变时是实心红——那会影响个税；归期不变时是普通主按钮）。归期会变时点确认先过一道 `support::confirm`，影响范围第一条是警示："税款所属期会从 2027-02 变成 2027-03；归期变了会影响个税的累计，差额在之后的月份退还或补收。"其余："新的税款所属期按新日期带出，原来填的那个（不论是带出来的还是手工改过的）被覆盖。"（服务分册 4.8 节要求确认框写明这一句）、"金额不变、不重算；每一行的快照附录里记下这次更正；记进操作日志。"确认后调 `correct_pay_date(月份, 实际日期)`。
- 成功：返回的 `PayDateCorrection.note` 用提醒通知弹出来（归期变了时服务层写明了影响；没变时也是一句现成的话，以服务层给的为准，服务分册 3.6 节、4.8 节）；页头的说明行加上"实际 2027-03-01 发放"。**不重算、不改任何金额**（总纲 3.6）。

### 5.8 复算核对的结果（对话框 `replay-form`，带表格的对话框，宽 860，内容区高 400）

已封账的月份才有（`payroll-replay`）。放后台跑（按钮禁用并画 `Spinner`），结果：

- 全部一致：不弹对话框，弹成功通知"复算 2027 年 1 月工资表：34 人全部一致"。
- 有不一致：弹这个对话框。最上面一行警示色的话（`widgets::warning_line("replay-warning", ..)`）："有 N 人的结果和封账时存的不一样。请把这份结果交给维护人员核对，不要改动已封账月份的数据。"（N = `rows − matched`）表 `replay-table`：工号、姓名、项目、封账时的数、重算的数——`ReplayReport.mismatches` 的 `ReplayMismatch`（`employee_no`、`name`、`item_label`、`stored_cents`、`replayed_cents`，都是服务层给的名字，修订版，总纲 3.6；起草时只有项目编码，8.1 第 2 条已裁定）。整行的原因在 `ReplayReport.notes`：解码失败、格式版本认不出这类，计不计发、按扣缴端改过的 R、备注这三样不同也一样——只计入人数、不在表里列条目（总纲 8.3 第 10 条）；`notes` 不空时在表下面逐条列（编号 `replay-note-{序号}`，次要色），表上面加一句"N 比表里的行数多出的人见表下面的说明。"按钮只有 `dialog-close`（"关闭"）。记日志由服务层做。

### 5.9 从 Excel 粘贴的预览（`paste-form`，带表格的对话框，宽 920，内容区高 440）

Ctrl+V 或"粘贴"之后、写入之前弹出。数据是 `preview_entries(月份, &changes)` 的 `EntryEditPreview`。

- 汇总行（`paste-summary`）："将写入 12 格（3 人、4 项），从某某（工号）的「考勤扣款」起铺开；跳过 2 格（只读列或越界）；被取整 1 格。"有错时另起一行红字："有 1 格有问题，这一块不会写入。"（有错整批不写，总纲 WP11）人数取 `EntryEditPreview.employees`，格数是 `cells` 里没有问题的条数，被取整的格数是 `rounded_cells`（表里带记号的就是）；跳过的格数由界面算落点时记下来。
- 工具行：勾选框 `paste-only-problems`（"只看有问题的格"）。
- 表 `paste-preview`（`grid::new_table`，可选行）：

| 键 | 列名 | 基准宽度 | 内容 |
|---|---|---|---|
| `employee_no` / `name` | 工号 / 姓名 | 92 / 80 | `PreviewCell.employee_no` / `name`（服务层翻好的，修订版加） |
| `item` | 项目 | 170 | `PreviewCell.item_label`（项目名称，修订版加） |
| `old` | 原来的值 | 130 | 右对齐（`old_cents`）；文字项（备注）左对齐显示 `old_text`；空是"—" |
| `new` | 新的值 | 130 | 右对齐（`new_cents`）；文字项显示 `new_text` |
| `note` | 说明 | 320 | 问题的原因（红字，`PreviewCell.problem`）；没有问题、但 `rounded` 为真的格写一句橙色的"已按这一项的取整方式取整"；都没有是空 |

`PreviewCell` 带着工号、姓名、项目名称，文字项的新旧文字，和逐格的取整标记 `rounded`（总纲 3.6，修订版加；起草时只有金额的新旧值和问题两样，8.1 第 16 条已裁定）。预览里的每一格都是服务层给的名字和数，界面不做任何对照。

- 按钮：取消（`paste-cancel`，什么都不写；自己拼的对话框，编号各起各的，0.2）、确认写入（`paste-confirm`，主按钮，`error_cells > 0` 时禁用）→ `set_entries(月份, &preview.changes, EntrySource::Pasted)`（`EntryEditPreview.changes` 是校验之后要去写的那一份，去重后的；修订版加的字段，界面原样交回去）→ 返回的 `EntryEditReport.view` 重画表格，这一块进撤销栈；`rounded_cells > 0` 时弹提醒通知"已写入 12 格，其中 1 格按取整方式取整了"（表里带橙色记号的就是被取整的格）。

### 5.10 从文件导入的预览

"从文件导入…"（`payroll-import`）→ `support::pick_files(false)` → `preview_sheet_import(月份, 路径)` → 和 5.9 同一个对话框，标题换成"从文件导入：预览"，汇总行写文件名、工作表名和"只取手工列"。文件按现行工资表的格式读：按表头文字认出考勤扣款、驻村补贴、七项代扣、备注几列，其余列（年度薪酬、公式列）忽略；按**姓名**认人（现行表没有工号列，二期方案 2.2），同名多人或找不到的行是错误；"代扣医疗"那一列是合并数，写进"代扣医疗基本险"，"大病医疗（固定金额）"那一项不动，预览顶部提醒一句——这些都是服务分册 4.9 节的做法，真实文件的格式**未核实**（总纲问题 24）。

确认后和 5.9 完全一样：`preview_sheet_import` 返回的 `EntryEditPreview.changes` 是校验之后要去写的那一份（修订版加的字段，总纲 3.6），原样交给 `set_entries(月份, &changes, EntrySource::Imported)`，界面不再按 `new_cents` 经 `format_cents` 拼回 `EntryChange`（总纲 8.4 第 18 条已裁定）。备注那一列也读进来：它是文字项，`changes` 里带着 `text`，预览里显示新旧文字（服务分册 4.9 节）；界面只按 `PreviewCell` 画。

### 5.11 导出工资表和工资条

- `payroll-export`：不能用一期的 `support::confirm`（它放不下一个勾选框），用一个小的自定义对话框 `export-form`（宽 520）：影响范围逐条（同一期名册导出 `crates/hr-ui/src/pages/roster.rs:425-444` 的写法）——"2027 年 1 月工资表，计发 34 人，其中内退（待岗）2 人。"（人数从 `PayrollView.lines` 里数，只是数数）；有三样情况时各多一句橙色提醒（交付分册第六章建议列的）："结果不是最新的：导出的是上一次计算的数，要先点「计算」。"（`needs_recalc`）、"有 N 人算不出来，他们的金额是空的。"（`problems` 不为空）、"本月有 N 笔一次性发放或补差，已计入实发。"（`adjustment_net` 里不为 0 的人数）；"有在岗却按固定月金额发的人"不在这里列（总纲 8.4 第 23 条裁定第 1 步不做——"名单与核对"的差异已经把这种情况列成解释不了的，8.1 第 23 条）。然后是"身份证号默认按掩码导出。"、勾选框 `export-reveal`（"导出身份证号的完整值"）——勾上时多一句警示色的说明"文件里有敏感信息，请妥善保管；这次导出会记进操作日志（含'导出完整值'）"。按钮：取消（`export-cancel`）、`export-choose`（"选择保存位置"，主按钮；勾了完整值时是实心红）。
- 之后 `cx.prompt_for_new_path(&起始目录, Some(&建议文件名))`（`AGENTS.md`第 10 节""另存为"对话框"；无头测试里它直接返回"没有选到"，所以导出流程的测试直接调页面的 `export_to(路径, 是否完整值, ..)`，同一期 `crates/hr-ui/src/pages/roster.rs:446-506`）。起始目录用 `support::export_dir(&service)`——WP21 把它从一期名册页的私有函数（`crates/hr-ui/src/pages/roster.rs:88`）挪进 `crates/hr-ui/src/support.rs`（总纲 4.2 的接力：WP20 → WP21 → WP26；修订版，8.1 第 22 条已裁定），名册页改为调用它，两个导出都从这里取。建议文件名在"另存为"之前问服务层要：`export_file_names(月份)` 返回 `ExportFileNames { payroll, pay_slips }`（不含扩展名，总纲 3.6，修订版加；形如"公司简称工资表YYYYMM"，规则第 1 步写在代码里，总纲 WP37 的验收），界面只在后面接上 `.xlsx`，不自己用月份拼。选到路径后在后台线程写文件，完成弹通知"已导出 2027 年 1 月工资表：在岗 32 人、内退（待岗）2 人"（两个数是 `PayrollExport.on_duty` / `monthly`）。
- `payroll-payslip`（WP38，2026-12-25 做完）：直接"另存为"，建议文件名用 `export_file_names(月份).pay_slips`（后面接上 `.xlsx`），在后台 `export_pay_slips`，通知"已导出 2027 年 1 月工资条：34 人"；取消"另存为"什么都不做。这个月用到了**自己加的工资项目**时换成提醒：`export_pay_slips` 的结果里带着这些项目的名称（`PaySlipExport.unlisted`），通知写成"已导出 … 工资条：34 人。本月用到了自己加的工资项目「交通补贴」，它们不在工资条上"——工资条的版式（交付分册 1.4）只定了预置项目各排在哪一栏，自己加的项目先不列，排在哪一栏等使用者看过样子再定。**2026-12-26 已改**：使用者说"听你的建议"，自己加的项目按"跟着它参与的小计走"排进对应的栏（版式细则在 `delivery.md` 1.4），`PaySlipExport.unlisted` 去掉了，通知只剩"已导出 … 工资条：N 人。"。一个人都没计发的月份服务层报错、不写文件。界面测试直接调页面的 `export_payslips_to(路径, ..)`，结果从 `slips_exported()` 读。

### 5.12 作废这个月份（`void-form`，宽 560）

从标题行的 `payroll-void` 打开，只有编辑中的月份有（已封账的不能作废，服务层的 `void_period` 会拒绝）。用 `ReasonForm::new` 加红色确认：内容是一个原因框（`void-reason`，必填，占位"例如：建重复了、建错了月份"），不设别的字段。

- 警示行（`ReasonForm` 的第一条，按警示画）："**作废后同一个月不能再建**；这个月的名单、手工项、补差记录都留着不删除，只是不能再改、不能计算、不能导出。"
- 其余各条一样重："2027 年 1 月工资表，名单 34 人，手工项 N 格。"（名单人数取 `PayPeriodView.member_count`；手工项的格数从 `PayrollView` 里数来源是手工、有数的格，只是数数——服务分册 4.0 节要求列这两样）、"已封账的月份不能作废。"、"这次作废（含原因）会记进操作日志。"
- 按钮：取消（`dialog-cancel`）、确认作废（`void-confirm`，实心红）。成功后调 `void_period(月份, 原因)`，关对话框、重新取数：页头变成"已作废"的样子，标题行的按钮全部收起，表格只读，弹通知"已作废 2027 年 1 月工资表"。

## 六、界面测试清单

### 6.1 接进两个现成的清单

**`crates/hr-ui/tests/table_heights.rs`**（归 WP41 改，总纲 4.2）：

- `rows_of`（`:26-40`）加四个分支：工资表 = 页面默认显示的那个月份（最新的一个没作废的月份，2.1.1；页面提供只读的 `displayed_month()`，测试问它要，不在测试里自己算）的行数（`service.payroll(月份).lines.len()`；示例库有两个月，总纲 WP39）；薪酬标准 = `salary_standards(None).len()`；个税资料 = `tax_deductions(None).len()`；工资规则 = `pay_items().len()`（那一页只有"工资项目"有表）。页面清单（`:85-95`）加 `Page::Payroll`、`Page::SalaryStandards`、`Page::TaxData`、`Page::PayRules`。
- 对话框里的表也要过：照 `the_import_preview_table_gets_real_height`（`:111-144`）再写几条——工资表的粘贴预览（页面提供 `open_paste_preview(文本, ..)`，喂一段内置的 3 行 × 4 列样例文本，不用文件）；税额核对、名单与核对、一次性发放清单、期初累计数向导第 2 步（都用示例库里现成的数据）；薪酬标准导入向导第 2 步和扣缴端税额导入的预览——这两条要文件：用服务层的公开函数 `write_standards_workbook(路径, &[StandardsImportRow])`、`write_agent_tax_workbook(路径, &[AgentTaxImportRow])` 写出编造的工作簿（总纲 3.6，修订版加，WP18、WP19 各加一个；做法同一期的 `hr_app::sample::write_roster_workbook`，`crates/hr-ui/tests/table_heights.rs:116`；行的类型由服务分册定，数据由测试给，8.1 第 24 条已裁定）；`hr-ui` 自己不加能写 Excel 的依赖（`crates/hr-ui/Cargo.toml` 的 `[dev-dependencies]` 只有 `gpui-kit` 和 `image`）。
- 工资表页在做法 A 下表格是可编辑表格组件，它的根节点同样是组件库写死的 `table`，这个清单的断言原样适用。

**`crates/hr-ui/tests/a11y_ids.rs`**（归 WP20 改，**只加四个页面**）：页面清单（`:41-57`）加 `Page::Payroll`、`Page::SalaryStandards`、`Page::TaxData`、`Page::PayRules`（总纲 4.2，修订版）。对话框的无障碍叠画测试**不写在这个文件里**：每个对话框归做它的那个包，写在该包自己的 `tests/pay_*_ui.rs` 里——各自调 `VisualTestContext::simulate_accessibility_activation()` 之后，用页面提供的打开方法把对话框叠在页面上画几帧（画法同一期 `tests/a11y_ids.rs:65-71`），因为无障碍树撞号只在两层界面一起画时才暴露（`AGENTS.md` 第 10 节）。分工：

| 测试文件 | 要叠着画的对话框 |
|---|---|
| `tests/pay_payroll.rs`（WP21） | 新建月份、不计发原因、名单与核对（再叠"加入人员"、再叠"移出名单"的确认框）、选列、实发为负的说明、粘贴预览（页面提供 `open_paste_preview(文本, ..)`，喂一段内置的样例文本）、导出、作废月份 |
| `tests/pay_editing.rs`（WP23） | **某一格正在编辑**的那一帧；从文件导入的预览 |
| `tests/pay_closing_ui.rs`（WP24） | 封账确认（有拦住的原因时；没有时；带"变化大"的标黄）、更正实际发放日期的确认框、复算结果 |
| `tests/pay_tax_check_ui.rs`（WP25） | 税额核对（再叠手工录入；再叠从文件导入的预览） |
| `tests/pay_adjustment_ui.rs`（WP26） | 一次性发放清单（再叠表单；表单的人员多选框**展开着**的那一帧） |
| `tests/pay_standards_ui.rs`（WP27）、`tests/pay_standards_import_ui.rs`（WP28） | 新增、作废；导入向导的预览步 |
| `tests/pay_tax_data_ui.rs`（WP29） | 新增、作废、导入预览、期初累计数向导的核对步（保存后有提醒的那一帧） |
| `tests/pay_rules_ui.rs`（WP30）、`tests/pay_tax_table_ui.rs`（WP31）、`tests/pay_items_ui.rs`（WP32） | 历史版本（再叠作废）、税率表编辑器、扣除标准编辑器、法定节假日编辑器、项目修改 |

由此定一条规矩：**同一时刻只开一个 `support::form_dialog`**——它的 `dialog-body`、`dialog-cancel` 是固定编号，两个同时开着必撞号。嵌套时底下那层用自己拼的 `window.open_dialog`（内容区另起编号），上面那层才用 `form_dialog`（5.3、5.5、2.1.6 都是这么排的）。

### 6.2 新增的测试文件和用例

文件名按总纲 4.2；每个用例在自己的临时目录里建带示例数据的服务（`crates/hr-ui/tests/common/mod.rs:21-36` 的 `sample_service`），测的是界面和服务层连在一起的过程。

| 文件 | 工作包 | 用例（名称是建议） |
|---|---|---|
| `tests/editable_grid.rs` | WP22 | `columns_render_according_to_their_declaration`；`read_only_cells_never_enter_editing`；`tab_enter_and_arrows_land_on_the_next_editable_cell`（含行尾换行、最后一格、跳过只读列）；`pasting_a_block_only_writes_editable_cells_and_drops_the_rest`（3 × 4 的文本只写可编辑的格，越界丢弃，回调给出的行、列、原文正确）；`each_committed_batch_is_reported_once`；`accessibility_ids_stay_unique_when_a_cell_is_editing`（激活无障碍后画几帧）；`the_grid_gets_real_height_inside_table_fit_host`（小验证的工程调不到 `table_fit::host`，4.1——真正的共存检查在这一条里） |
| `tests/pay_payroll.rs` | WP21 | `an_empty_database_shows_the_empty_state_and_the_create_button`；`the_new_period_dialog_is_prefilled_by_the_service`（月份、计划发放日期、税款所属期和 `next_period_defaults()` 给的一致；没设发薪日时日期是空的）；`creating_a_period_fills_the_header_and_the_member_rows`（月份用"最后一个月的下一个月"算出来，不写死）；`turning_off_the_included_switch_requires_a_reason_and_greys_the_row`（不选原因就地提示；确认后整行变灰、这一格里除开关外没有别的带编号的元素、开关的提示文字里带着原因、操作日志里有一条）；`refreshing_the_members_keeps_switched_off_rows_and_lists_what_changed`；`a_manually_added_member_can_be_removed_with_a_reason`（"手工加入的人"小表里只有 `joined_by == manual` 的行；要原因、记一条日志；移出后他不在名单里、重新取名单之后也不回来；按规则进名单的人不在小表里，按钮点不到）；`voiding_a_period_needs_a_reason_keeps_its_rows_and_blocks_recreating_it`（作废后页头写着原因、时间、操作人）；`a_closed_period_is_read_only`（双击不出编辑框，页头有"已于…封账"那句）；`the_payroll_table_gets_real_height`；`month_navigation_shows_the_right_period`；`a_half_set_payday_blocks_the_new_month_dialog_and_points_to_the_rules`（`next_period_defaults()` 报错时对话框不开，错误提示带着"去工资规则"）；`the_tax_check_banner_says_where_the_agent_tax_goes`（`shared_tax_periods` 里有比本月晚的月份时写"录在后一笔 ×× 月上，本月不用录"，不写"还没有录入"） |
| `tests/pay_editing.rs` | WP23 | 见 6.4 |
| `tests/pay_closing_ui.rs` | WP24 | `the_close_dialog_lists_this_and_last_month_side_by_side`（人数、各项合计和 `CloseCheck.this_month` / `previous` / `changes` 一致；上个月不存在或已作废时没有后两栏）；`notable_changes_are_flagged_the_same_way_as_the_service_says`（"变化大"的标记和服务层给的 `notable` 一样；说明里的阈值文字和 `pay_rules()` 里本月生效的那一版一致）；`blockers_keep_the_period_open_and_are_listed_one_by_one`；`an_earlier_month_sharing_the_tax_period_must_be_closed_first`（第 ⑦ 条，原因的文字来自服务层）；`an_earlier_tax_period_still_open_blocks_the_close`（第 ⑧ 条）；`the_go_close_buttons_switch_to_each_month_in_must_close_first`（`must_close_first` 里有几个就有几个"去封 ×× 月"的按钮，点了页面切到那个月份）；`a_previous_month_still_open_is_shown_side_by_side_with_a_note`（上个月还在编辑中时两栏照常显示，旁边有"上个月还没封账，数字还会变"）；`a_missing_agent_tax_is_unlocked_by_writing_the_close_note`（只有这一条拦住、写了说明就能封）；`a_successful_close_makes_the_page_read_only`；`correcting_the_pay_date_moves_the_tax_period_and_is_logged`；`replaying_a_closed_period_reports_a_match`；`replay_mismatches_come_with_names_and_item_labels` |
| `tests/pay_tax_check_ui.rs` | WP25 | `entered_agent_tax_shows_all_three_figures`；`rows_with_a_difference_are_flagged`；`applying_the_agent_tax_changes_r_marks_the_cell_and_is_logged`；`the_unresolved_count_drops_to_zero`；`restoring_the_system_value_clears_the_mark`；`agent_tax_cannot_be_entered_when_a_later_month_shares_the_tax_period`；`unmatched_rows_in_the_import_preview_are_reminders_not_errors`（预览里不在名单里或本月不计发的行是提醒色、`has_errors` 为假；确认后只写入 `rows`，通知里写跳过几人） |
| `tests/pay_adjustment_ui.rs` | WP26 | `missing_required_fields_are_reported_in_place`；`no_tax_requires_a_category`；`an_adjustment_changes_r_or_v_in_the_grid`；`selecting_several_people_registers_the_same_payment_for_each`（选 3 人登记一次，清单里多 3 条、每人的实发都变，操作日志只有一条）；`a_rejected_person_blocks_the_whole_batch_and_is_marked_under_the_picker`（选 3 人、其中一人被服务层拒绝：一条都不写、操作日志里没有这一条、那个人被标在下拉框下面并从选中里去掉、其余两人仍选着；改好再点"登记"只登记剩下的）；`a_tax_difference_links_a_closed_month_and_is_never_taxed`（种类选"税款差额"：计税方式固定"不计税"、名目只有"退还多扣的税款""补收少扣的税款"、原月份只列已封账的；名目选"补收少扣的税款"时交给服务层的金额是负数；没填原因不能保存）；`the_people_picker_reports_every_selected_person_however_many`（多选框的事件给出的清单和选中的一致，保存时从状态上现读，不靠事件记住的值）；`voiding_requires_a_reason_and_is_logged` |
| `tests/pay_standards_ui.rs` | WP27 | `adding_a_segment_updates_the_list_and_cuts_off_the_old_one`；`overlapping_dates_are_reported_in_place`；`voiding_requires_a_reason`；`the_table_gets_real_height`；`arriving_with_go_salary_standard_selects_that_person`（从员工详情跳过来时停在那个人、选中他现行的一段） |
| `tests/pay_standards_import_ui.rs` | WP28 | `the_wizard_goes_through_every_step`；`errors_block_the_confirm_step`；`confirming_updates_the_list`；`the_preview_table_gets_real_height` |
| `tests/pay_tax_data_ui.rs` | WP29 | `a_deduction_can_be_added_edited_and_voided`；`overlapping_periods_are_reported_in_place`；`an_amount_above_the_reference_shows_a_reminder_after_saving`；`the_opening_wizard_fills_everyone`（任职受雇月份数的默认值来自 `tax_opening_drafts`）；`opening_warnings_are_shown_with_names_after_saving`（`TaxOpeningReport.warnings` 不空时对话框不关、逐条带姓名；"回去改"选中第一个人）；`a_rejected_opening_row_selects_that_person_by_employee_number`（有一行不合法时整批不写、回到第 2 步，按 `Issues` 的 `field` 选中那个人，原因画在右边表单下面）；`the_table_gets_real_height` |
| `tests/pay_rules_ui.rs` | WP30 | `saving_a_value_updates_the_list_and_is_logged`；`an_invalid_value_is_reported_in_place`；`filling_with_the_reference_does_not_write_until_saved`；`rules_without_a_reference_have_no_fill_button`；`a_scope_label_says_which_month_the_rule_follows`；`the_close_change_ratio_is_one_of_the_pay_rules`（13 项里有它，带填入按钮） |
| `tests/pay_tax_table_ui.rs` | WP31 | `filling_with_the_policy_puts_the_reference_in_every_row`；`removing_the_last_bracket_cannot_be_saved`；`saving_a_new_table_is_used_by_the_tax_check` |
| `tests/pay_items_ui.rs` | WP32 | `renaming_an_item_renames_the_column`；`adding_an_item_asks_for_no_code_and_the_service_assigns_one`；`disabling_an_item_with_a_formula_is_refused`；`two_items_cannot_share_a_formula`；`the_table_gets_real_height` |
| `tests/pay_flow.rs` | WP41 | 封账演练的界面版：录入扣缴端税额 → 补录扣除、重算 → 按扣缴端的数改 R → 封账 → 改工资表被拦住并说明原因 → 扣除记录追溯到已封账期出现提示、不拦 → 下个月登记一笔"税款差额"（退还多扣税款，不计税）和一笔退票重发 → 实发为负的行被标红、不处理不能封账 → 复算一致（二期方案第 8 章、总纲 WP41 的每一步都要有断言） |
| `tests/pay_status_attr_ui.rs`、`tests/pay_mask_ui.rs`、`tests/pay_early_retirement_ui.rs` | WP35、WP36、WP34 | 见附录 |

### 6.3 写这些测试时照做的规矩

都来自 `AGENTS.md` 第 10 节"无头测试"那几条：

- "触发事件"和"断言结果"分成两次独立的窗口操作（组件事件的订阅回调要等当前界面事务结束才触发）；"往输入框打字"和"点保存"也分开。`cx.executor().run_until_parked()` 把后台任务跑完。
- 页面导航 `shell.navigate(..)` 单独一次 `cx.update_window`；等侧栏过渡要把时钟拨过去（`advance_clock(300ms)`）。
- 行数、行号、月份、金额都不写死：按姓名找行，人数用 `hr_app::sample::listed_count()`，"新建的月份"用最后一个月份加一个月。示例数据在 WP39 还会补薪酬标准、扣除记录和两个月的工资表，一变全部界面测试要重跑。
- `window.find` 找不到会 panic，不确定存在时用 `try_find`；同一个编号出现多次用 `find_all` 或 `find_all_by_role`；可点的按钮 `disabled()` 返回 `None` 而不是 `Some(false)`。
- 表单比可见范围高时先滚动再点：`window.scroll("dialog-body", ScrollDelta::Pixels(point(px(0.), px(400.))), cx)`，`advance_clock(600ms)`，再画帧（`crates/hr-ui/tests/employee_editing.rs:913-925`）。对话框里带表格的（粘贴预览、税额核对）表格自己滚动；滚表格时目标是外面包的那层 `div().id("<对话框编号>-table").test_support()`（2.5 开头的做法）——组件库写死的表格根节点 `table` 在同屏有两张表时会重复，`table_fit::host` 的容器又只有 `.id(..)`、没有 `.test_support()`（`crates/hr-ui/src/table_fit.rs:237-240`），测试里都靠不住（`AGENTS.md` 第 10 节"无头测试里的对话框按钮和提示条"）。`window.scroll` 对表格管不管用（一期的测试没有滚过表格）**未核实**（8.2 第 17 条），施工时先试；不行就改用滚轮事件。
- 带表格的对话框和页面都要量"确认按钮的底边不超出窗口"（`crates/hr-ui/tests/employee_editing.rs:821-850` 的写法）。
- 出错说明要断言"画在字段下面"（带编号的元素存在并且紧挨着输入框，`crates/hr-ui/tests/system_pages.rs:478-487`），不能只查表单内部的状态。
- 导出流程不经过"另存为"（无头测试里它直接返回没选到），直接调页面的 `export_to(路径, ..)`。
- 缺依赖时显式失败，不悄悄跳过（`AGENTS.md` 第 6 节）。

### 6.4 可编辑表格的键盘与粘贴测试（`tests/pay_editing.rs`）

按键用 `window.press("tab", cx)` 这种写法（第 0 期 `spikes/p0-validation/tests/ui.rs:95`、`:124` 用过 `press("ctrl-v")`、`press("enter")`）；剪贴板用 `cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(文本)))`（`spikes/p0-validation/tests/ui.rs:82`）。按到表格之前先单击它，让表格拿到焦点（`:86-92`）。进入编辑用页面的方法 `begin_edit(行, 列)`（第 0 期 `:115` 的做法；测试框架有没有模拟双击的接口**未核实**）。

| 用例 | 步骤 | 断言 |
|---|---|---|
| 改一格 | `begin_edit` → 往编辑框打 `1500.5` → `press("enter")` | 服务层里这一格变了；操作日志有一条"改了哪个月：几人几格"；同一行的应发、个税、实发按新数重画；编辑结束 |
| 填错 | `begin_edit` → 打 `abc` → `press("enter")` | 不写库；这一格的输入框描红；底部说明行出现 `payroll-cell-problem`，文字含项目名称和怎么改；还停在编辑状态 |
| 只读格 | `begin_edit(行, fixed_wage 那一列)` | 没有编辑框（`try_find` 是 `None`）；按 Enter 也没反应 |
| Tab 跳格 | 在考勤扣款上编辑 → 打数 → `press("tab")` | 确认了这一格，正在编辑的格变成同一行驻村补贴那一格（中间没有别的可编辑列时）；在"大病医疗"上按 Tab 跳到"代缴公积金"而不是中间的只读列；行尾按 Tab 到下一行第一个可编辑格 |
| Enter 跳格 | 编辑中 `press("enter")` | 确认并到下一行同一列 |
| Esc | 打几个字后 `press("escape")` | 值不变，编辑结束，这一格仍是选中的格 |
| 粘贴带预览 | 选中一格 → 写剪贴板（3 行 × 2 列）→ `press("ctrl-v")` → 出现预览对话框 | 点取消：什么都不写；再来一次点 `paste-confirm`：写进 6 格，日志一条"来自粘贴"；撤销栈多一批 |
| 粘贴有错 | 剪贴板里一格是 `abc` | 预览里那一格是红的，`paste-confirm` 禁用；关掉预览后表格没变 |
| 撤销重做 | 改一格 → `press("ctrl-z")` | 回到原值（服务层里的数也回来了，日志里多一条"改回"）；`press("ctrl-y")` 又变回去；栈空时按键没反应、按钮是灰的 |
| 已封账 | 切到已封账的月份 `begin_edit(..)` | 不进编辑；编辑类的按钮不画 |
| 没保存就切走 | 编辑中打了字、不确认，切到上个月 | 内容合法：先确认再切；内容不合法：留在本月并弹提醒通知 |

无头测试里中文字形窄，"一行放得下""格子里的字没被截断"这类结论不在这里下，靠 6.5 的截图。

### 6.5 真实窗口截图清单

每一类新版面至少一张，1366 × 768 和最大化（全屏）各看一次（`AGENTS.md` 第 6 节）。做法同一期：脚本在仓库外 `%TEMP%\hr_sys_profile\`（`shot_pages.ps1`、`shot_review.ps1`，可能被系统清理，丢了按 `AGENTS.md` 第 10 节的做法重写）；点击只用投递的鼠标消息，不移动使用者的指针、不占剪贴板；**运行前告知使用者**；只能用编造的示例数据。截图放 `docs/screenshots/phase2-<页面>-<场景>-<尺寸>.png`（总纲 4.2 的命名），发现的问题和处理记进 `docs/phase2-dev/acceptance.md`（WP42）。

| 页面 | 场景 | 1366 × 768 | 最大化 | 要看什么 |
|---|---|---|---|---|
| 工资表 | 编辑中、默认列 | ★ | ★ | 页头标题和标签、说明行放得下；标题行两行按钮和汇总不挤；工具行放不放得下；固定四列；白底 / 浅灰底分得清；合计行和列对齐；底部说明行 |
| 工资表 | 某一格正在编辑 | ★ | | 编辑框和格子一样大、字没被截；当前格高亮 |
| 工资表 | 横向滚到最右边 | | ★ | 固定列不动；实发工资、备注看得见 |
| 工资表 | 所有横幅同时出现（含点「计算」报缺参数那一条） | ★ | | 表格还剩几行；横幅上的按钮点得到、文字不被按钮压住 |
| 工资表 | 实发为负的行 | ★ | | 红字、铅笔和钱的记号、姓名后面的小三角、停上去的提示 |
| 工资表 | 已封账的月份 | ★ | ★ | 页头那句封账说明；只读的样子；只剩导出、工资条、更正日期、复算、查看税额核对 |
| 工资表 | 已作废的月份 | ★ | | 页头那句作废说明；一个按钮都没有；表格只读 |
| 工资表 | 空状态 | ★ | | 引导按钮在；说明的话完整 |
| 工资表 | 新建月份对话框 | ★ | | 三个字段是服务层预填的（没设发薪日时日期是空的、必填）；税款所属期跟着发放日期变 |
| 工资表 | 不计发原因对话框 + 变灰的行 | ★ | | 变灰的行里"本月计发"一格**只有开关**，没有被挤成一团的文字，行高仍是 44px；停在那个开关上，提示里带着完整的原因 |
| 工资表 | 名单与核对对话框（重新取名单之后）+ "移出名单"的确认框 | ★ | | 差异表有高度；三类标签看得清；"手工加入的人"小表有高度；结果块逐项列得出；确认框第一条是警示 |
| 工资表 | 粘贴预览对话框（含一格错误、一格被取整） | ★ | | 红的那一格；确认键是灰的；文字项显示新旧文字；取整的格有橙色记号 |
| 工资表 | 税额核对对话框（有差异）+ 手工录入 | ★ | | 七列放得下；状态标签在窄列里看得清 |
| 工资表 | 税额核对：本月不是这一期的最后一笔（横幅和对话框） | ★ | | 横幅写"扣缴端的税额录在后一笔 ×× 月上，本月不用录"，不是"还没有录入"；对话框的说明句；录入、导入、改 R 三个按钮是灰的 |
| 工资表 | 扣缴端税额导入的预览（三类都有） | ★ | | 汇总行放得下；可写入的（中性）、提醒的（橙色：工号重复、姓名不一致、不在名单里或本月不计发）、错误的（红色：税额不是数字或为负）三种分得清 |
| 工资表 | 一次性发放清单 + 表单（选了"不计税"） | ★ | | 名目一栏出现后表单还在对话框里够得着；两个勾选框不画 |
| 工资表 | 一次性发放表单：多选了十几个人（下拉展开着） | ★ | | 人员框只有一行高，没有被撑高；下拉里选中的带对勾；底部的"全选筛选出来的人""清空"点得到 |
| 工资表 | 一次性发放表单：整批被拒（一个人被标出来）；种类选"税款差额" | ★ | | 被拒的人写在下拉框下面、看得清；税款差额时计税方式是固定的说明、名目只有两种、原月份只有已封账的 |
| 工资表 | 封账确认：没有拦住的原因（有 2 人不计发，有一项"变化大"） | ★ | | 警示行、事实、不计发的人和原因那一行、本月 / 上个月并排的合计、"变化大"的标黄和阈值那一句、实心红的确认键 |
| 工资表 | 封账确认：上个月还在编辑中 | ★ | | 并排的两栏照常显示；人数和合计旁边有"上个月还没封账，数字还会变" |
| 工资表 | 封账确认：有拦住的原因（含"排在前面的月份还没封账"） | ★ | | 原因逐条；确认键是灰的；"没录入扣缴端税额"那一条后面跟着怎么解开；⑦⑧ 成立时有"去封 ×× 月"的按钮 |
| 工资表 | 更正实际发放日期（归期会变时的确认框） | ★ | | 第一条是警示；实心红的确认键 |
| 工资表 | 复算结果对话框 | ★ | | |
| 工资表 | 选列对话框 | ★ | | 26 项三列排得下、能滚 |
| 工资表 | 导出对话框（勾了完整值，带"结果不是最新的"提醒） | ★ | | 确认键变实心红；警示的话放得下 |
| 工资表 | 作废月份对话框 | ★ | | 第一条是警示；实心红的确认键 |
| 工资表 | 深色主题的默认样子 | ★ | | 浅灰底在深色下看得出来；红字、橙字对比够 |
| 薪酬标准 | 列表 + 新增对话框（带着"旧的一段自动截止"那一行） | ★ | ★ | 追溯提示的横幅 |
| 薪酬标准 | 批量导入向导第 2 步（用带问题行的文件） | ★ | | 问题表有高度；汇总行放得下 |
| 个税资料 | 扣除记录 + 新增对话框 | ★ | ★ | 保存后的提示横幅（追溯、超过参考标准）放得下 |
| 个税资料 | 期初累计数向导第 2 步；第 3 步保存后有提醒 | ★ | | 左表右表单；默认的任职受雇月份数在表里；提醒逐条带姓名，"回去改"点得到 |
| 工资规则 | 整页（含"还没有设置"的几号发工资那一行——它没有填入按钮） | ★ | ★ | 三张卡片；参数行的输入框、月份、按钮对齐 |
| 工资规则 | 历史版本对话框（含已作废的一版） | ★ | | 值一列显示存库的值文本 |
| 工资规则 | 税率表编辑器（按现行政策填入之后） | ★ | | 七行不用滚就看得全 |
| 工资规则 | 扣除标准编辑器、法定节假日编辑器 | ★ | | |
| 工资规则 | 工资项目表 + 新增对话框（没有编码一栏）+ 修改对话框（预置项目的只读项） | ★ | ★ | 12 列横向滚动；只读项的样子 |
| 导航 | 工资组展开（四个页面）、折叠成图标栏 | ★ | | 和另外五组的样子一致 |

另外两件事不在截图清单里、但要有人做：单元格里的中文输入法（`AGENTS.md` 第 9 节；小验证时顺手做）；高分屏缩放（仍未验证，`AGENTS.md` 第 11 节）。

## 七、留给施工时决定的细节

这些是做的时候看着实物定的事，本分册不替它们下结论；定了以后回写到这里和 `acceptance.md`。

1. **公式列的浅灰底铺在哪**：铺在格子上会盖住组件库的悬停、选中底色；截图里看不出悬停的话改成只给表头上色（`th_bg`）加文字色区分。
2. **比例框填小数还是百分数**：本分册定的是"框里填的就是存库的小数文本（`0.40`），旁边一句写死的说明（'0.40 表示 40%'）"——界面不做任何换算，最不容易出错（评审清单里"`hr-ui` 里不出现比例、税率的算式"；领域分册的 `parse_ratio` 也只认这种写法）。如果使用者试下来更习惯填 `40`，再加服务层的换算用例，界面还是只传文字。
3. **列的基准宽度**：2.1.2 的数是估算，按截图调；调完把 `tests/shell.rs` 里那种"基准宽度之和"的常量同步（如果有用例断言它）。
4. **"现行 / 历史"的判定月份**：薪酬标准和扣除记录的列表里按"今天所在的月份"判；如果使用者更想看"最近一个工资月份的口径"，改一个取月份的函数。
5. **实发为负的行怎么进处理说明**：现在只有横幅的"去处理"一个入口；要不要在那一格上再加一个"处理…"的小按钮，看截图里格子挤不挤。
6. **编辑中失焦**：光标离开编辑框时（点了别处、切了窗口）文字有改动怎么办——确认、还是取消但记住内容。本分册的默认是"记住内容、格子描红、再双击时带着它打开"；小验证里看手感。
7. **在选中的格上直接打字或按 Enter / F2 进入编辑**（Excel 的习惯）：涉及输入法组合中的按键，默认不做；小验证第 9 项过了再考虑。
8. **Delete 键清空选中的可编辑格**、**Ctrl+S**：默认不做（每一步确认都已写库）。
9. **`set_entries` 单格保存的耗时**：它写库后自动重算整月。人少的时候感觉不到；人多（几百人）时如果连续 Tab 有迟滞，改成后台做加乐观显示。
10. **嵌套对话框的 Esc 和焦点**：Esc 只关最上面一层、关掉后焦点回到下面那层——要实测；不对的话在下面那层的 `on_close` 里把焦点放回去。
11. **已作废的月份能不能导出**：默认不能（只看不导）。
12. **系统参数页要不要加一个到"工资规则"的跳转**（二期方案 7.1 提过）：第 1 步默认不加。
13. **选了 B 时的入口按钮名字**："编辑手工项…"，放工具行右边，替掉"粘贴"；主表上双击一行也打开。
14. **通知里写不写金额**：本分册的通知都不写金额（和日志一个口径）；要写的话只写"保存了什么"，不写整月的合计。
15. **选列对话框要不要让"实发工资"固定在右边**（`fixed_right()`，必须排在最后）：看 A 的截图里找实发方不方便再定。
16. **表头要不要分三组**（"发放项｜扣款项｜实发"，组件库的 `group_headers`，`组件库 src/table/delegate.rs:88-90`）：多一行表头就少一行数据（每行表头 36px，`组件库 src/table/data_table.rs:154-157`），1366 × 768 下默认不加，靠列名和 1 里的表头底色区分。
17. **从文件导入一次性发放、把一次多选登记的记录整批作废**：第 1 步不做（5.3；总纲 1.2 也定了不做）。每人金额不同的从文件来才有意义，那要先定文件格式，契约里也没有预览和写入用例；整批同一笔的用多选登记就够。使用者提出需要时再加，做法照 2.5 的向导。
18. **"本月计发"那一格的基准宽度**：去掉原因文字后从 132px 收到 100px（2.1.2），够不够放下开关和表头"本月计发"四个字，看截图再调。

## 八、契约里发现的问题和未核实的事

### 8.1 契约的缺口和它的裁定（总纲 8.4；本分册不改总纲）

起草时列出的 26 条总纲 8.4 已经逐条裁定（修订版）。下表左两栏是当时的缺口和本分册**现在**怎么写，最右一栏是裁定；"已采纳"的契约都改在总纲 3.5、3.6，本分册各处已经跟齐。修订版改契约时又冒出三条（第 27～29 条）——总纲 8.7 也都裁定了（第 27、28 条采纳，第 29 条顺手采纳）。

| # | 问题 | 本分册怎么写 | 总纲 8.4 的裁定（修订版；"已采纳"的契约已经改了，本分册已跟齐） |
|---|---|---|---|
| 1 | 封账确认要"列出人数和各项合计、和上个月并排对比、变化大的标黄"（二期方案第 4 章功能清单），起草时 `CloseCheck` 里没有上个月的合计，也没有"变化大"的阈值 | 5.6：四栏的文字行（项目、本月、上个月、变化），`notable` 的行标黄；上个月不存在或已作废时不画后两栏 | 已采纳：`CloseCheck` 加 `this_month` / `previous`（`MonthTotals`）和 `changes`（`TotalChangeRow`）；阈值做成参数 `pay.close_change_ratio`（3.5，参考值 0.10，2.4 的工资规则因此是 13 项）；WP17 算、WP24 画 |
| 2 | 复算结果里只有项目编码，粘贴预览的 `PreviewCell` 只有编号；`ReplayDifference` 表达不了非金额的差异，解码失败没有放原因的地方 | 5.8、5.9 直接用带工号、姓名、项目名称的结构，整行的原因在 `notes` | 已采纳：`ReplayMismatch` 带工号、姓名、项目名称，`PreviewCell` 带工号、姓名、项目名称，`ReplayReport.notes` 放整行的原因（非金额的差异和解码失败一样只计入人数） |
| 3 | 结构化参数"行和值文本"的编解码没有公开函数 | 2.4.2、2.4.3：界面只调领域层的 `parse_*` / `format_*`，不拼、不拆 JSON | 已采纳：`pay_rule.rs` 加 `parse_/format_withholding_table`、`format_deduction_standards`、`parse_/format_holidays` 和 `resolved_versions`（领域分册的修订版已经列出，`domain.md` 1.3 节；WP3 做） |
| 4 | 工资表页"显示完整身份证号"没有按月份的用例 | 页面上只有掩码，完整值只在导出时勾选（5.11） | 定了：第 1 步不做（总纲 1.2、3.7）；使用者提出要时再加按月份的用例 |
| 5 | `PayWarningView` 的字段要总纲定稿 | 2.1.3、5.4 按它的字段写 | 已采纳，照服务分册的字段写进 3.6 |
| 6 | 新建月份对话框没有预填值 | 5.1：打开时调 `next_period_defaults()` 取月份、计划发放日期、税款所属期 | 已采纳：加 `next_period_defaults() -> PeriodDefaults`（3.6，服务层 WP10 做；没设发薪日时日期为空） |
| 7 | 一期的选列对话框是私有的 | 2.1.5：在 `pay/` 里照着另写，不改一期的文件 | 照本分册的写法做，不用谁定 |
| 8 | 补扣的金额由谁取负 | 5.3：界面取负后交服务层——补扣，和税款差额里名目是"补收少扣的税款"的 | 定在界面（总纲 1.5 第 11 条、3.6） |
| 9 | 薪酬标准、扣除记录、补差的清单不带姓名 | 2.2、2.3、5.3 直接取 `SalaryStandardRow` / `TaxDeductionRow` / `AdjustmentRow` 里的工号、姓名（、部门） | 已采纳：三个用例的返回类型跟着改（3.6）；存储与服务分册要改返回类型和测试（总纲 8.6） |
| 10 | `PayPeriodView` 没有作废的三栏 | 2.1.1：已作废的月份显示原因、时间、操作人 | 已采纳：加 `void_reason` / `voided_at` / `voided_by`（3.6） |
| 11 | 期初累计数没有导入用例 | 2.3.2 的向导只做手工录入 | 推迟：第 1 步不做文件导入（总纲 1.2；扣缴端导出格式没有样例，问题 24） |
| 12 | 合计行画在表格下面会不会对不齐 | 4.2 第 7 项：小验证里看，对不齐就改成表格的最后一行 | 不改契约：WP0 的结论 |
| 13 | 小验证 30×27 列，页面 26 列 | 多出的列当"使用者后加的项目" | 不用改 |
| 14 | 服务分册草拟的展示结构待总纲采纳 | 本分册各处都按它写 | 已采纳：全部写进 3.6 |
| 15 | WP34 要给 `Go` 加变体 | 2.2.2：`Go::SalaryStandard(EmployeeId)` 由 WP20 加好，WP34 直接用 | 已采纳，归 WP20（总纲 4.2：`support.rs` 接力 WP20 → WP21 → WP26，`shell.rs` 只改 `go`） |
| 16 | `PreviewCell` 显示不出文字项的新旧值和哪几格被取整 | 5.9：文字项显示新旧文字，取整的格带记号 | 已采纳：加 `old_text` / `new_text` / `rounded` |
| 17 | `set_entries` 不知道改动来自哪一种 | 2.1.4、5.9、5.10：三个入口分别传 `EntrySource::Single` / `Pasted` / `Imported` | 已采纳：加参数 `source`（3.6、3.7） |
| 18 | `preview_sheet_import` 的结果要自己拼回 `EntryChange` | 5.10：预览里的 `changes` 原样交给 `set_entries` | 已采纳：`EntryEditPreview.changes`（3.6）；备注列也进 `changes`（带着 `text`，服务分册 4.9 节） |
| 19 | 编辑中的月份改不了计划发放日期 | 5.1：编辑中的月份不放入口 | 不做（总纲 1.2）：新建时填，封账时填的日期就是定稿；使用者提出要再加用例 |
| 20 | 手工加入的人没有"移出名单"的入口 | 2.1.6："名单与核对"里的"移出名单"，要原因、记日志 | 已采纳：加 `remove_member`（3.6、WP10）——只对手工加入的行，置 `active = 0` 不删除；界面上哪一行能移出按 `PayLineView.joined_by` 判断（第 27 条，总纲 8.7 也已采纳） |
| 21 | 新增工资项目的编码由谁起 | 2.4.4：界面不设编码一栏 | 已采纳：服务层起（3.6 的 `save_pay_item`，`code` 为空时由服务层起一个，起法写进服务分册） |
| 22 | 导出的建议文件名要在"另存为"之前拿到；`export_dir` 是私有的 | 5.11：`export_file_names(月份)` 给文件名；`support::export_dir`（WP21 挪进来） | 已采纳：加 `export_file_names`（3.6、WP37）；`export_dir` 挪进 `support.rs`（WP21，总纲 4.2 的接力） |
| 23 | 导出确认框要列"有在岗却按固定月金额发的人" | 不列（5.11） | 不采纳：第 1 步不做——"名单与核对"的差异已经把这种情况列成解释不了的，导出确认框再列一遍是重复 |
| 24 | 界面测试要服务层提供写编造工作簿的函数 | 6.1：用 `write_standards_workbook` / `write_agent_tax_workbook` | 已采纳：两个公开函数（3.6，WP18、WP19 各加一个） |
| 25 | 多人登记要整批一个事务；`support.rs` 没有归属 | 5.3：调 `save_adjustments`，被拒的人标在下拉框下面；`pick_many_field` 写在 `support.rs` 里 | 已采纳：加 `save_adjustments`（3.6）；`support.rs` 接力 WP20 → WP21 → WP26，`pick_many_field` 归 WP26 |
| 26 | `off_reason` 是编码还是名称；`off_note` 页面上看不到 | 2.1.2、5.6 按"名称"写；补充说明进悬停提示 | 已采纳：`off_reason` 是名称，`PayLineView` 加 `off_note`（3.6） |
| 27 | （修订版新增）"移出名单"只对手工加入的行，但 `PayLineView` 没有"是不是手工加入的"（`pay_member.joined_by` 没带出来）；差异表里也只有在"计发了、不在名册里"那一组才看得到"手工加入"的解释 | 2.1.6：对话框里单列"手工加入的人"小表（`joined_by == JoinSource::Manual` 的行），"移出名单"只对它开放 | 已采纳（总纲 8.7）：`PayLineView.joined_by: JoinSource`（3.1.5 的 `rule` / `manual`，3.6 第 2 轮修订）；WP11 的验收加一条、WP21 按它判断 |
| 28 | （修订版新增）`save_tax_openings` 某一行是错误时整批不写，但每条的 `field` 都是 `"tax_opening"`，界面指不到是哪一个人、哪一项 | 2.3.2：被拒时按 `field`（工号）在人员表里选中那个人，原因列在右边表单下面 | 已采纳（总纲 8.7）：`field` 放那个人的工号、文字前面带"某（工号）："（3.6，和 `save_adjustments` 一样）；WP13 的验收加一条 |
| 29 | （修订版新增）`close_check` 的 ⑦⑧ 两条拦住的原因里写着"要先封的那个月份"，但 `blockers` 只是一串文字，做不出"直接切过去"的按钮 | 5.6：按 `CloseCheck.must_close_first` 画"去封 ×× 月"的按钮，点了切到那个月份 | 顺手采纳（总纲 8.7）：`CloseCheck.must_close_first: Vec<PayMonth>`（⑦⑧ 涉及的月份，从小到大、去重，3.6）；按钮做不做由本分册定——做 |

### 8.2 未核实的事（施工前先核实）

1. **按键上下文的优先级**：项目自己绑的 `tab` / `shift-tab` 能不能在表格外面那层接住、又抢在外壳根节点的 Tab 之前（3.1）——WP0 第 2 项。
2. **测试框架有没有模拟双击的接口**——没有就用页面的 `begin_edit`。
3. **`theme.muted` 当"浅灰底"在四套主题（青绿 / 蓝 × 浅 / 深）里的实际效果**，以及它会不会盖住悬停底色——截图。
4. **单元格里的 `Switch` 点不点得到**（组件库对"操作列"的说法是 `Column::selectable(false)`，`组件库 src/table/column.rs:200-211`；没有在单元格里放过开关的先例）——WP21 的无头测试加截图。
5. **嵌套对话框的 Esc 和焦点**（七、10）。
6. **新图标画出来的样子**（0.4）。
7. **尺寸都是估算**：状态栏的高度、各行的实际高度、工具行放不放得下。
8. **`TaxPeriod::of(date)` 是否存在**：总纲 3.3 写的是"同上"，领域分册 1.2 节把它列在 `TaxPeriod` 名下（`/* 同上，另加： */`），代码还没有——施工时核对；没有之前 5.1、5.7 里"发放日期所在的税款所属期"要等它。
9. **单元格里的中文输入法**（gpui-kit 1.0.0 上连输入框里的人工实测都还没做，`AGENTS.md` 第 9 节）。
10. **高分屏缩放**（仍未验证）。
11. **滚轮消息会不会动焦点**（4.2 第 8 项）。
12. **"从表格复制回 Excel"要用的写剪贴板接口**不在第 1 步范围（总纲 1.6 第 5 条），本分册没有涉及。
13. **组件库的表格有没有正文里的分组标题行**（2.1.6 没有靠它，用"哪一类"一列的标签区分）——要用的话先查 `组件库 src/table/delegate.rs`。
14. **`card_header_actions` 的 `actions` 放两行按钮之后，标题和汇总是否仍然纵向居中、高度会不会把工具行挤下去**（2.1.1）——截图。
15. **从文件导入的真实文件格式**（现行工资表的表头文字、扣缴端导出的格式）：总纲 1.6 第 1、2 条、问题 24，未核实。
16. **展示结构的字段**：服务分册草拟的那一批（`PayWarningView`、`MemberRefresh`、`DiffRow`、`SimpleImportPreview`、`AgentTaxImportPreview` 等）总纲 8.4 第 5、14 条已经采纳、写进了 3.6（修订版）；施工时若再改名，本分册 2.1.2、2.1.3、2.1.6、5.4、5.5 里的字段名跟着改。
17. **无头测试里怎样滚表格**（`window.scroll` 对 `DataTable` 管不管用；一期的测试没有滚过表格）——施工时先试（6.3）。
18. **组件库的 `Combobox` 一期没有用过**（在 `crates/hr-ui/src` 里搜不到）：自己画触发框（`render_trigger`）之后读屏软件读到的值是什么；下拉底部脚里的两个按钮（`footer`）点不点得到、会不会一点就把下拉关掉；放进 `Form` 的 `Field` 里高度是不是 36px（`Sizable` 的尺寸要和 `metrics::CONTROL_HEIGHT` 对上）；几十个人时下拉自身滚不滚（`menu_max_h`）——WP26 的无头测试加截图（5.3、6.5）。
19. **修订版才加进总纲 3.6 的用例和结构**（`remove_member`、`save_adjustments`、`next_period_defaults`、`export_file_names`、税款差额的校验、`CloseCheck` 的本月 / 上个月汇总、`EntryEditPreview.changes`、三个带姓名的行类型）：存储与服务分册 2026-12-22 的修订版已经补上细则（它的 4.1、4.4、4.6、4.8、4.9、4.11 节），本分册按它和总纲写的；施工时两份若再改，以总纲为准、回头改本分册对应的地方。
20. **小验证的工程调不到 `table_fit::host`**：`spikes/p0-validation` 不依赖 `hr-ui`，`table_fit::host` 又是 `pub(crate)` 的（`crates/hr-ui/src/table_fit.rs:222`）；小验证里只能用同构的容器验，真正的共存检查在 WP22 的 `tests/editable_grid.rs` 里（4.1）——总纲 8.7 意见 4 采纳了这个写法。
21. **存储与服务分册的修订版早于总纲 8.7**：它的 4.2 节 `PayLineView` 还没有 `joined_by`、4.4 节 `save_tax_openings` 被拒时 `field` 还是 `"tax_opening"`（`docs/phase2-dev/service.md:1148`）、4.8 节的 `MonthTotals` 还没有 `status`、`CloseCheck` 还没有 `must_close_first`——总纲 8.7 已经列给它要改；本分册的 2.1.6、2.3.2、5.6 按总纲 3.6 写，施工前核对它已经改了。

### 8.3 施工后按真实窗口截图做的调整（2026-12-25，薪酬标准、个税资料、工资规则三页和工资表页面）

后段的页面合并进主目录之后，逐页用真实窗口（1366 × 768 和最大化，编造的示例库）截图核对，页面本身和每个对话框都看过。下面是核对之后改掉的地方（第 7 条"尺寸都是估算"兑现），改完都重新截图确认过（截图和细节见 `screenshot-checks.md` 同日的两节）：

| # | 哪里 | 看到的问题 | 改法 |
|---|---|---|---|
| 1 | 薪酬标准列表（2.2） | 基准列宽合计 1302px，1366 × 768 下表格约 1080px：出横向滚动条，最右的"状态""备注"看不见 | 基准列宽改成合计 1076px（`standards/view.rs` 的 `COLUMNS`）；宽屏多出来的宽度仍按比例分给各列 |
| 2 | 个税资料列表（2.3） | 同上，合计 1132px，"备注"被挤出可视区（页面是空表时看不出来，是有数据的表才暴露的） | 基准列宽改成合计 1052px（`tax_data.rs` 的 `COLUMNS`） |
| 3 | 薪酬标准批量导入向导第 1 步的说明（2.5） | 说明写成"发法（年薪制 / 固定月金额）……生效月份（如 2027-01）、备注（可不填）"，照着做表的人会把括号连同里面的字写进表头，导入时报"缺了发法、生效月份"（用编造的文件试出来的） | 表头的文字单独成句、填法另起一句（`standards_import.rs` 的 `FILE_NOTE`）；2.5 的表里已经同步 |
| 4 | 专项附加扣除参考标准的编辑器（2.4.3） | "大病医疗"那一行的项目下拉显示成 `serious_illness（字典里没有登记）`，露出了编码 | 下拉里叫得出中文名称的用名称（`tax_table.rs` 的 `UNLISTED_NAMES`），显示成"大病医疗（字典里没有登记）"；叫不出名称的（使用者自己改过参数文字）只好原样显示 |
| 5 | 导入扣除记录的预览（2.3.3） | 内容区写死成"窗口高度 − 180px"，文件里一行问题都没有时对话框下面空着一大块 | 有问题表才定高，没有问题时只限高（`ImportPreview::shows_table`）；回归断言加在 `tests/pay_tax_data_ui.rs` |
| 6 | 工资表页的标题行和页头（2.1.1） | 编辑中的月份两行按钮，加上两条常态横幅，1366 × 768 下表格只露出三行数据 | 标题行的按钮并成一行，三项合计挪到页头的说明行（`payroll/view.rs` 的 `render_title_row`、`render_header`）；表格区从 131px 到 214px。2.1.1 的示意图和文字已经同步 |
| 7 | "有 N 人算不出来"的横幅（2.1.3） | 两句话在 1366 × 768 下折成两行 | 压成一句（各人的原因本来就在姓名旁的红色叉号上）；2.1.3 的表里已经同步 |
| 8 | 工具行"从文件导入：没有通过"（5.10） | 只有一行原因，对话框也占着 440px，下面空着一大块 | 整份被拒时内容区只限高、按内容收起来（`payroll/editing.rs` 的 `open_preview_dialog`）；回归断言加在 `tests/pay_editing.rs` |
| 9 | 粘贴 / 导入的预览表（5.9） | 文字项的新值（备注）伸到"原来的值"那一格里；汇总里的"2 人 × 3 项"像乘法 | 两列值的格子单行、超宽加省略号；汇总改成"2 人、3 项" |

核对时看到、**没有改**、要使用者定的四处：

- **工资表页的表格还能再高一些，但剩下几处动到确认过的界面约定**：① "还没有录入扣缴端算出的税额"这条提示每次算完工资都在、占 40px，改成"税额核对…"按钮上的记号能再多露 1 行；② 行高 44px 在这张录入用的表上用 36px，能再多露 1～2 行；③ 底部的操作提示行（38px）挪走或只在第一次显示。全做的话 1366 × 768 下估计能露 6 行（现在 3 行整加大半行）。请使用者定做哪几项。
- **工资规则页每个参数占两行**（名称、说明、参考值在上面，"说明"输入框和按钮在下面），一行约 144px，1366 × 768 只看得到 4 个参数（一期系统参数页一行约 57px）。这是照 2.4.1"下面一行是说明和靠右的按钮"做的；要不要压成一行（说明输入框放到值旁边）请使用者定，改的话 `rules/view.rs` 的 `render_row` 和相应测试要跟着动。
- **工资项目表 12 列在 1366 × 768 下要横向滚动**（2.4.4 就是这么设计的：基准列宽合计比卡片宽，"取整方式""导出列""状态"要滚过去才看得到）。12 列压不进 1080px；要全看得见得合并"计入应发 / 计入社保合计 / 计工会经费基数"三列，这要改 2.4.4 的表，请使用者定。
- **导入预览只有计数和问题清单，没有逐行的数据**（2.5 第 2 步；总纲"能只看有问题的行"这个目标在这两个简单导入上只做到"有问题的行列出来"）。要逐行列出来得改服务层的 `SimpleImportPreview`，不在界面分册的范围，请使用者定要不要做。

## 附录：一期界面上的三处改动（WP34、WP35、WP36）

都按总纲 4.3 各自的那一条；这里只写版面和元素编号。

### WP34 内退生活费改由薪酬标准来（界面，条件包；只在默认口径问题 13 答复"内退由系统发"时做）

> **2026-12-26 已做完**（使用者答复"内退由公司发"，按"内退生活费由本单位发、进系统工资表"理解）。和下面的设计有三处出入：详情"内退"一栏的标签压到十个字以内（"内退时生活费（税前）""现行生活费"），这一栏的标签栏放宽到 144px——原来的"办内退时的月生活费（税前）""现行生活费（薪酬标准）"在 1366 宽的窗口里折成两行（真实窗口看到的）；没填生活费时"办理后"写"还没填（必填）"；税后那一栏的只读框没有挂小字（只在税前那一栏下面写"发的时候由系统按月计算，现行的生活费到「工资 › 薪酬标准」修改"）。记录在 `acceptance.md` 第 12 节。

- 办内退的表单（`crates/hr-ui/src/pages/status_change/form.rs:760-776`）：只留 `change-allowance-before`（说明改成"内退月生活费（税前，元）"），去掉 `change-allowance-after`；读取那边（`:443-454`）不再读税后；"办理后"那一块加一句"发的时候由系统按月计算"。
- 内退记录的表单（`crates/hr-ui/src/pages/employees/records.rs:975-1001`）：`rec-allowance-before`、`rec-allowance-after` 改成只读（`support::locked_text_field` 的样子），说明改成"办内退时的标准（税前）""办内退时的标准（税后）"，下面一行小字"发的时候由系统按月计算，现行的生活费到「工资 › 薪酬标准」修改"；读取那边（`:745-753`）原样带回。
- 员工详情"内退"一栏（`crates/hr-ui/src/pages/employees/panes.rs:554-560`）：两个金额的说明加"办内退时的"；多两行"现行生活费（薪酬标准）"（编号 `employee-early-current`，后面一个文字按钮 `employee-early-go`"去修改…"，经 2.2.2 的跳转）和"最近一期实发"（编号 `employee-early-last-net`，没有工资表时写"—"）。数据来自 WP33 的服务层。
- 测试：新增 `tests/pay_early_retirement_ui.rs`；一期的 `crates/hr-ui/tests/people_pages.rs` 里办内退的用例（`:140`、`:270`、`:354`、`:481`，位置取自总纲 WP34）跟着改，不是删掉；做完重跑 `--test people_pages`。截图：详情"内退"一栏、办内退的表单。
- 跳转用的 `Go::SalaryStandard` 由 WP20 加好（2.2.2）；本包不碰 `support.rs`、`shell.rs`（总纲 WP34，修订版）。

### WP35 在岗状态的"工资口径"（`crates/hr-ui/src/pages/dictionary.rs`，可另加 `dictionary/pay_attr.rs`）

- 只在编辑「在岗状态」这一类字典的取值时，表单多一个下拉 `dict-pay-policy`（"工资口径"：年薪制 / 固定月金额 / 不进工资表；可有可无，不选就按编码的默认口径，总纲 3.2 `default_policy`），说明"决定这个状态的人进不进工资表、按哪一种发法；新建工资月份取名单时用"。存进 `ItemAttrs.pay`（WP1 加的字段）：新增取值时属性从空开始（`crates/hr-ui/src/pages/dictionary.rs:279`），修改时沿用原来的属性（`:266-271`），服务层原样保存。
- 测试：新增 `tests/pay_status_attr_ui.rs`——把内退的工资口径改成"不进工资表"后，新建月份的名单里没有内退的人；原有字典页的测试（`crates/hr-ui/tests/shell.rs:600`、`:844`、`:912`，位置取自总纲）照旧。

### WP36 掩码规则加银行卡号（`crates/hr-ui/src/pages/parameters/structured.rs`）

- 掩码规则的编辑表单（`render_mask`，`:357-403`）多一格 `mask-card-tail`（"银行卡号保留后几位"，必填，默认 4），铺成两列；效果预览（`mask_preview`，`:679-725`）多一行"银行卡号"，示例用全 0 加末尾 1234 的编造号码。
- 测试：新增 `tests/pay_mask_ui.rs`；重跑 `--test retirement`（`:301`，总纲 WP36 给的位置）和 `--test system_pages`。
