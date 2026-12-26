# HR_SYS 二期开发方案（第 1 步：月度工资表）—— 总纲与共享契约

> 日期：2026-12-21　　状态：**开发方案，待评审**。评审通过后，本文和它带出的四个分册（见文末"分册索引"）是第 1 步施工的唯一依据。
> 依据：项目规范 `AGENTS.md`；二期工作方案 `docs/phase2-plan.md`（下文记作"二期方案"，引用它的节号）；一期设计方案 `docs/phase1-design.md`（记作"一期设计方案"）；第 0 期验证报告 `docs/p0-validation.md`；仓库现有代码。
> 本文引用的 `路径:行号` 都是编写时读过的。组件库的源码在本机 `~/.cargo/registry/src/mirrors.aliyun.com-*/gpui-component-1.0.0/` 下，引用时记作 `组件库 src/table/state.rs:91`。
> 编写本文时**没有运行任何构建或测试**（任务约束），没有打开 `data/` 和 `target/release/演示版`，没有改动任何已有文件。写"未核实"的地方，施工前要先核实（清单在 1.6 节）。
> 引用记法：口径问题记作"问题 N"，都在二期方案第 10 章；工作包记作 WP + 编号，都在第四章。
> 本文里出现的金额、比例都是说明用的数，不是任何人的真实工资；示例里的人名一律用"某"。
>
> **修订记录（2026-12-22，交叉评审第 1 轮）**：按评审的 12 条意见和四个分册的缺口表修订。每条意见采纳还是不采纳、分册的每个缺口怎么定，逐条记在第八章；契约的变化集中在 3.1、3.3、3.6，文件归属的变化在 2.8 和 4.2。修订时同样**没有运行任何构建或测试**，没有改动本文以外的文件。
>
> **修订记录（2026-12-22，交叉评审第 2 轮）**：按评审的 4 条意见和四个分册第 2 轮修订说明里要总纲跟着改的事项修订，逐条记在 8.7。契约的变化在 3.3（`resolve` 的第二个例外、`payroll_run::tax_amounts`、第 7 步的调整记录防呆）和 3.6（`next_period_defaults`、`save_adjustment` 的两条规矩、`PayLineView.joined_by`、`MonthTotals.status`、`CloseCheck.must_close_first`、`save_tax_openings` 的 `field`、`save_pay_item` 的编码起法）；工作包 WP0、WP1、WP3、WP7、WP9～WP11、WP13～WP15、WP17、WP22、WP24、WP40 的文字跟着改，依赖和可并行没有变。修订时同样**没有运行任何构建或测试**，没有改动本文以外的文件。
>
> **修订记录（2026-12-22，交叉评审第 3 轮）**：评审 1 条意见（`tax_amounts` 只看手工项、第 7 步却写所有发放项，字面不一致）和四个分册第 3 轮修订说明里要总纲定的事项，逐条记在 8.8。契约的变化：3.3 的 `tax_amounts` 和第 7 步改成"所有启用的项目一视同仁、不看来源"；`resolve` 的说明补上第三个有条件的键；3.6 的 `save_tax_openings` 写明个税参数没设置时用参考值照样过 `check_opening`，`close_check` 多一种拦住的情形（整月算不出来），`CloseCheck` 加 `change_threshold`，`save_adjustments` 拒绝同一个人出现两行；WP40 的命令行带上可选的税款所属期。工作包的依赖和可并行没有变。修订时同样**没有运行任何构建或测试**，没有改动本文以外的文件。

## 一、范围与默认口径

### 1.1 这份方案管什么

- 只覆盖二期方案第 8 章的**"第 1 步 月度工资表"**：做到"每月工资在系统里算出来，导出成和现在一样的表"，并且封得了账、算得回来。
- 二期方案第 10 章的口径问题**还没有答复**（`docs/phase2-plan.md:4` 写的是"答复之前不开工"）。使用者现在要求按方案编制开发方案并实施，所以本文把第 10 章的**建议答案当作默认口径**，逐条标明出处，并写明答复不同时要改什么。默认口径不是替使用者做决定：代码一律做成参数和属性，答复来了改数据或改一个模块，不推翻重来。
- 问题 27（历史对账的通过标准）、问题 28（封账的含义）涉及改 `AGENTS.md` 的措辞，**不在开发方案范围**：记为"待使用者确认"，代码按二期方案 5.6 的读法做（封账只锁结果）。
- 问题 25、26（有没有下级单位、子公司，有没有代发代扣）：**假设没有**。假设不成立时的影响写在默认口径表和第七章。
- 各层的细节（表怎么读写、界面怎么排、测试怎么写）交给四个分册；本文定的是**层与层之间的契约**：表、类型、模块划分、函数签名、用例清单、工作包边界。契约要改，先改本文。

### 1.2 第 1 步的交付物和它们的落点

对照二期方案第 8 章"第 1 步"开头的**小验证**和**七项交付物**：

| # | 交付物（二期方案第 8 章） | 做完的样子 | 落在哪些工作包 |
|---|---|---|---|
| 0 | 可编辑表格的小验证（量级小，不算正式功能） | 并在第 0 期的验证工程 `spikes/p0-validation` 里用真实窗口确认（不另起工程，理由见第八章意见 11）：单格编辑、Tab／Enter 跳格、整块粘贴（带预览）、撤销；左侧固定列和横向滚动；和一期"表格要有高度"的做法（同构的容器）能共存——和一期 `table_fit::host` 本身放在一页里是不是真的共存，验证工程依赖不到 `hr-ui`，放到 WP22 的验收里查（第 2 轮修订）。结论写成文档，决定工资表页面走"就地编辑"还是"弹出小表格窗口" | WP0 |
| 1 | 迁移 004 起：十张表 | 一期的库升级后多出十张空表；升级前自动备份；旧数据一字不动 | WP2（表结构随 WP1 定） |
| 2 | `hr-domain`：算薪、个税、三种计税方式、工会经费、取整、不足月折算、实发为负、参数按月份取值，全部配单元测试 | 每个公式都是纯函数并有边界测试；同一段输入永远算出同一个结果 | WP1、WP3、WP5、WP6、WP7、WP8 |
| 3 | 页面：工资表、薪酬标准、个税资料、工资规则 | 左侧菜单"工资"组里出现四个页面；每一页在 1366×768 下可用并有真实窗口截图 | WP20～WP32 |
| 4 | 一次性发放、补发补扣、和扣缴端核对税额、封账、快照与复算 | 二期方案第 8 章的"封账演练"整条走得通（录入扣缴端税额 → 改 R → 封账 → 改不动 → 追溯提示 → 下月补差 → 复算一致） | WP15～WP17、WP23～WP26、WP41 |
| 5 | 导出：和现行表列一致、表头一致的 Excel，加一张内退（待岗）人员发放表；工资条（收尾，来不及挪到第 3 步） | 导出的工作表用 Excel 打开，列的顺序、表头和现行表一样；记操作日志 | WP37、WP38 |
| 6 | 操作日志、掩码规则的扩展 | 计算、核对、封账、补差、导出都有日志且不写金额；掩码规则里加上银行卡号（第 3 步用） | WP4、WP36 |
| 7 | 演示库补上编造的薪酬标准、个税资料和两个月的工资表，用"补缺"方式 | 演示版用 `--top-up` 补上，不重建；使用者自己登记的数据不动 | WP39 |

**本步明确不做的**（分册和评审里问到、这里定下来；要做时按"契约要改先改本文"的规矩加用例）：

- **期初累计数的文件导入**。二期方案 7.3 提过"导入或录入"；扣缴端导出文件的格式还没有样例（问题 24），第 1 步的小向导只做逐人录入（任职受雇月份数由服务层给默认值，3.6 的 `tax_opening_drafts`）。`tax_opening.source` 第 1 步只会是 `typed`。
- **工资表页面上整表显示完整身份证号**。页面上只有掩码；完整值只在导出时勾选、二次确认、记日志（3.7）。
- **编辑中的月份改计划发放日期**。新建时填；封账时填的日期就是最后的计划发放日期（3.1.4），中间不改。
- **从文件导入一次性发放、整批作废补差**（每人金额不同的从文件来才有意义，要先定文件格式）；**奖金单独计税**（视问题 2）。
- **对账工具里 R 列的完整对账**要以拿得到扣除记录、期初累计数为前提（WP40）；拿不到时 R 列只能报"个税断链"，验收记录里如实写明。

### 1.3 第 2～4 步（本方案不做，只说明边界）

- **第 2 步 社保公积金**：参保信息、缴费基数、比例与上下限做成带生效日期的记录和参数，六项代扣从"手工录入"切成"按基数和比例算"——本文把代扣项目做成普通的"手工项"，第 2 步只换它们的 `source` 和公式，表结构不用动。
- **第 3 步 发放与更正**：工资卡、银行代发文件、退票重发、按月固定项、工资条版式、扣缴端导入文件——工资卡表 `bank_account`、按月固定项都挂在本文建的工资月份和名单上；掩码规则里的银行卡号在 WP36 先加好。
- **第 4 步 视口径而定的扩展**：年终绩效的分配、退休返聘等人员的发放、上报汇总——全部取决于口径答复，本文不设计，只在默认口径表里写"答复不同时要改什么"。

### 1.4 默认口径（二期方案第 10 章的建议答案）

"答复不同时要改什么"分三档：**改数据**（改一条记录、一个参数值或一项属性，不动代码）；**改模块**（改某一个工作包负责的代码，契约不变）；**推翻设计**（契约要改，回到本文重新评审）。标 ★ 的是二期方案认定第 1 步开工前必须有答复的。

| 问题 | 按建议怎么做（默认口径） | 出处 | 答复不同时要改什么 |
|---|---|---|---|
| 1 ★ 年度薪酬的口径 | 按"税前、含年终部分、不含单位缴费"登记；一个人可以有多段，自某月 1 日起生效，新的一段生效时旧的自动截止到上个月末；月中入职的首月、离职当月按"在职计薪天数 ÷ 月计薪天数（现值 21.75）"折算；按计薪天数还是按日历天数折算做成参数 | 二期方案 5.3、6.4 | 折算方式、月计薪天数：改数据（`pay.proration_basis`、`pay.month_paid_days`）。要求月中调薪当月生效：改模块（WP6 的薪酬标准取值从"整月"改成按日期段）。要求年度薪酬不含年终：只改界面说明和演示数据 |
| 2 ★ 年薪剩余部分怎么发 | 第 1 步把它登记成"一次性发放"，计税方式选"并入当月"或"不计税"；"单独计税"的算法（奖金除以 12 找税率档）**默认不做** | 二期方案 5.4、5.6，问题 2 | 答复"单独计税、且发放在启用之后"：追加一个领域模块（WP5 的 `tax.rs` 加一个函数和一个工作包），存储不用改（`tax_method = separate` 已预留）。答复"在启用之前发"：只改期初累计数的数据 |
| 3 ★ 应发工资不含驻村补贴 | 默认计入应发；"是否计入应发"是每个工资项目的属性 | 二期方案 5.2、5.3 | 改数据：把"驻村补贴"这一项的 `in_gross` 改成否 |
| 4 ★ 考勤扣款填正数还是负数 | 填正数，系统当扣款项处理；第 1 步仍靠手工录入 | 二期方案 5.3 | 改模块（WP4 预置项目的符号约定、WP11 的录入校验）并改预置数据 |
| 5 社保基数、比例、公积金取整、社保年度 | 第 1 步六项代扣仍然手工录入，只把每个项目的"取整方式"做成属性（现值：公积金"到元、四舍五入"，**待答复**）；比例和基数留到第 2 步 | 二期方案 5.5、5.8 | 改数据（`pay_item.rounding` 的值） |
| 6 其他单位代缴的养老、失业（L、N 列） | 这两项的个税属性默认"与计税无关"（不在本单位税前扣除） | 二期方案 5.4 | 改数据：把这两项的 `tax_attribute` 改成"税前扣除的三险一金" |
| 7 医疗后面的"+1 元大病" | 拆成"医疗基本险"和"大病医疗（固定金额）"两个项目，导出时合并成现在的一列 | 二期方案 5.2 | 改预置项目和导出的列对应（改模块：WP4、WP37） |
| 8 ★ 个税改成在系统里算 | 按累计预扣法在系统里算；启用后头 1～2 个月原来的 Excel 照做、逐人比对；断链不以现在的 R 列为准，以扣缴申报表的"应预扣预缴税额"为准 | 二期方案 5.4 | 不同意：推翻设计（个税部分整体重做）。第 49 列是什么、断链减的是什么：只影响对账说明，不影响代码 |
| 9 ★ 启用月 | 代码不写死启用月；启用不在年度第一个税款所属期时，每人录入"本年度截至上一期"的期初累计数（`tax_opening`） | 二期方案 5.4 | 改数据（期初累计数的内容、演示数据的月份），不改结构 |
| 10 ★ 专项附加扣除从哪来 | 两个来源都支持：按人录入金额和起止月份（按税款所属期），或从文件导入；标准是参考表，录入前请财务核对 | 二期方案 5.4、7.3 | 只能导入：简化录入界面（改模块：WP29） |
| 11 ★ 工会经费 | 比例（现值 0.5%）、基数取哪一项（现值：税后工资 T）、两步取整（现值：基数到十元、经费到元，都是四舍五入）全部做成参数；**默认值是一套常见的做法，待书面确认**，正式库里不自动写入 | 二期方案 5.3 | 改数据（`pay.union_*` 四个参数） |
| 12 ★ 取整 | 每个项目每人每月算完就四舍五入到分，再参与下一步相加（和一期金额规则一致，`crates/hr-domain/src/money.rs:1-4`）；公积金按问题 5 | 二期方案 5.3 | 改数据（项目的取整方式）。要求"不取整到分"做不到：库里存的是整数"分"（`AGENTS.md` 第 5 节），只能改显示 |
| 13 ★ 哪些人进工资表、各按什么发 | 在岗的人按年薪制；内退、待岗的人按"固定月金额"，第 1 步就做：办内退时用一期内退信息表的税前数自动生成一条薪酬标准，之后只改薪酬标准，内退信息表的两个金额列改成只读的"办内退时的标准"；退休、未入职不进；离职当月进当月工资表并折算；退休返聘、劳务派遣、非全日制不进；内退人员社保的个人部分从生活费里扣；实发为负的行标红，记成"欠扣"下月补扣，或填手工处理的说明 | 二期方案 5.3、5.6、6.3～6.5 | 答复"内退照旧在系统外发"：改数据（在「在岗状态」字典上把内退的工资口径设成"不进工资表"，WP35），并**跳过 WP33、WP34**。待岗要别的发法：改模块（WP6 新增一种发法）。生活费不够扣另有办法：改模块（WP17 的封账检查、WP15 的欠扣流程） |
| 14 ★ 工资月份与封账 | 自然月一个工资月份；每月的顺序是"系统计算 → 和扣缴端核对 → 封账 → 发放"，封账时填计划发放日期，要二次确认；封账后不能改，不提供"解除封账"，更正只在之后的月份补发或补扣；并入当月计税的补发，计入实际发放当月的个税 | 二期方案 5.4、5.6 | 要求"解除封账"：和红线 4 冲突，要先由使用者改 `AGENTS.md`（不在本方案范围），属推翻设计。答复"补发不并入当月"：改模块（WP9 的累计收入装配） |
| 15 经济补偿金、复职人员的累计 | 第 1 步不做经济补偿金的计税；复职人员沿用原工号，当年的个税累计接着算 | 二期方案 6.4 | 复职后累计要重新起算：改模块（WP9 的历史装配）。补偿金要计税：追加模块（放第 4 步） |
| 16 工资条 | "一人一段"的 Excel 工资条，打印走"导出后打印"；放在第 1 步收尾，来不及挪到第 3 步 | 二期方案 7.3 | 改模块（WP38 的版式） |
| 19 高管的发法 | 上级单位有核定的，就把核定的数登记成"年度薪酬"，不做负责人薪酬标准流程 | 二期方案 3.2 | 不变；要负责人薪酬标准流程时放第 4 步 |
| 21 工资金额的保密 | 沿用"这台电脑不多人共用、不加口令"；导出工资表、工资条都记操作日志；日志里**不写金额**；备份文件里有工资数据，界面提示妥善存放 | 二期方案 9、问题 21 | 要加工资口令：推翻"不加口令"的前提，新增登录模块（不在第 1 步） |
| 22 ★ 几号发、发哪个月的工资 | **不替使用者猜**。每个工资月份记"计划发放日期"和"税款所属期"；税款所属期按发放日期所在月带出、可以改；累计按税款所属期归期；同一期发几笔的合并计算。代码两种发法都支持，发薪日和"当月／次月"是两个参数，正式库里不自动写入 | 二期方案 5.4、5.8 | 改数据（`pay.pay_day`、`pay.pay_month_lag` 和演示数据的月份）。答复里若税款所属期不等于"发放日期所在月"：改模块（WP10 带出税款所属期的那一个函数） |
| 23 当月不该发工资的人 | 每人每月一个"本月是否计发"的开关，默认按状态的规则带出；关掉要选原因、记日志，不改档案里的状态；档案里有、规则没带出来的人可以手工加进编辑中的月份。原因做成字典，预置几条常见的（借调、停薪留职、长期病假、入职当月缓发、其他），**待使用者列出实际情况** | 二期方案 6.3 | 改数据（「不计发原因」字典的取值） |
| 24 ★ 和扣缴端的衔接 | 不做联网，靠文件。核对放在封账之前：扣缴端算出的本期税额录进来或导进来，逐人比对；有差异先补录输入、重算，仍有差异按扣缴端的数改 R（要确认、记日志）。第 1 步的导入只支持"工号、姓名、本期税额"这样的简单表格；扣缴端的真实格式等经办人给样例 | 二期方案 5.4、7.3 | 扣缴端导不出：只手工录入，不改代码。有样例文件：改模块（WP19 的解析部分） |
| 25 有没有下级单位、子公司 | 假设没有，所以工资总额管理整块不做、工资月份不分单位 | 二期方案 1、3.1 | 有：追加一个迁移给 `pay_period`、`salary_standard` 加 `unit_id`，工资表按单位各建月份——存储、服务、界面都要动，属改模块但面很广，请尽早答复 |
| 26 有没有代发代扣、事后结算 | 假设没有；个别的用「其他单位代缴」两项和不计发开关处理 | 二期方案 3.2 | 成批的、要和对方对账的：第 4 步再做简化版 |
| 27 ★ 历史对账的通过标准 | **待使用者确认。**按建议执行：除个税那一列外逐人逐项一致，每一处差异都有书面原因；个税那一列改和扣缴申报表比。`AGENTS.md` 第 6 节那一句的措辞由使用者确认后自己同步，本方案不改它 | 二期方案 8、问题 27 | 使用者不同意放宽：对账工具照旧输出逐人逐项（含 R 列）的比对，判定标准由使用者掌握；代码不变 |
| 28 ★ 封账的含义 | **待使用者确认。**代码按二期方案 5.6 的读法做：封账只锁结果（这个月份的工资表、快照、补差记录不能改），薪酬标准、扣除记录这些输入的日期段可以追溯到已封账的月份，已封账月份不重算，靠快照保证能复算 | 二期方案 5.6、5.7，问题 28 | 使用者要求连输入的日期段也锁住：推翻设计（累计预扣法的"补报扣除少扣的补回来"就做不了，要回到二期方案重新定） |

**补充口径**（分册编写时新冒出来的四条，二期方案第 10 章没有给编号，记作"补充 A～D"；修订版新增）：

| 编号 | 按建议怎么做（默认口径） | 出处 | 答复不同时要改什么 |
|---|---|---|---|
| 补充 A 任职受雇月份数怎么数 | 从期初累计数的月份数起算，本年度里每一个"人在名单里"的已封账**税款所属期**加 1；**不计发的月份也算**（不计发不改档案状态，人还是本单位职工；一期只算一个月，同期发几份不重复算）；系统里没有建工资月份的月份不算。**请财务确认** | 二期方案 5.4；存储与服务分册 3.4 | 答复"不计发不算"：改模块（WP9 装配 `history` 的一个条件） |
| 补充 B 实发为负时工会经费的基数 | 照公式算：基数为负时四舍五入远离零、向下取负无穷方向（税后工资 −655.00 → 基数 −660.00 → 经费 −3.30 → −3.00）。这是现行表公式的原样。**2026-12-26 使用者答复"负数时按 0"**：`union_fee` 已改成基数不大于 0 时经费为 0，测试、示例数据和两步说明里的期望值同日改过 | 领域分册 2.7 | 已做 |
| 补充 C 封账后才发现的税额差异 | 记成一笔"税款差额"（`pay_adjustment.kind = tax_difference`，3.1.7）：挂在本月或之后的编辑中月份上、关联已封账的原月份、不计税、金额带符号（正数是退还多扣的税款，负数是补收少扣的税款）、原因必填。现金进实发工资；以后各期算累计时，原月份的已预扣税额按"存下的 R − 这类记录的金额之和"计，累计跟着扣缴端的数走。**退还的金额不能让原月份的已预扣税额变成负数**：超过"存下的 R − 已经登记的税款差额"的，保存时就拒绝，并说明那一个月实际扣了多少、最多还能退多少——差得比这还多，说明差异不止出在那一个月，要按月份分开登记（第 2 轮修订，存储与服务分册第八节 C24 的默认做法）。**请财务确认**有没有跨月合并更正的情况 | 二期方案 5.6 | 要把现金的补发补扣和"记"拆成两笔记录：改模块（WP15、WP26），表结构不变。答复"允许一笔税款差额跨几个月、退还的可以比原月份扣的多"：改模块（去掉 WP15 保存时的这一条上限检查；领域层 `tax_for_period` 对负数的检查还在，装配出来是负数的人照旧进"算不出来"） |
| 补充 D 封账的先后顺序 | 同一税款所属期里，工资月份在前的先封；本纳税年度里，税款所属期在前的先封；违反时 `close_check` 拦住并说明。这是技术上的约束（累计只认已封账的月份），没有别的做法 | 存储与服务分册 0.2 第 7 条 | — |

### 1.5 技术上的默认做法（不是业务口径，评审可以推翻）

这些是本文为了让各层能同时开工而定下的做法，和业务无关：

1. **参数值不自动写进正式库。**预扣率表、扣除标准、工资比例这些"现值"只作为代码里的参考值，供"按现行政策填入""按现行工资表填入"两个按钮使用；正式库里由使用者点按钮、核对后保存（和一期法定退休年龄表的做法一样，`AGENTS.md` 第 0 节）。演示库由示例数据直接填上。
2. **预置的工资项目随启动补齐。**工资项目是结构不是参数：程序每次启动按编码把缺的预置项目补上，已有的（改过名、调过顺序的）一律不动（同一期字典的做法，`crates/hr-app/src/seed.rs:438-443`）。
3. **整月计算是一个纯函数。**把算一个工资月份需要的全部输入装进一个结构，交给 `hr-domain` 的一次调用，得到全月结果；快照存的就是这个输入，复算就是把存下来的输入再算一遍。界面不自己算任何一格。
4. **改了手工项就自动重算整月。**服务层每次保存手工项后立刻重算受影响的公式格并把结果存下；"计算"按钮留给"薪酬标准、扣除记录、参数改了之后手动刷新"。已按扣缴端的数改过的 R 格不会被重算冲掉，要恢复系统数得单独操作。
5. **R 格不能直接键入。**要改成扣缴端的数，只能走"税额核对"里的按钮（留痕）；页面上所有公式格都不可直接键入。
6. **操作日志不写金额。**摘要写"几人、几项、哪个月"，和一期"日志里不放敏感值"的约定一致（`crates/hr-app/src/service.rs:510`）。
7. **快照每一行自包含。**一人一行，行里带着这个人用到的参数版本和项目属性；复算不查库。
8. **封账的拦截做两道。**服务层每个写入口先检查月份是不是"编辑中"（给出看得懂的提示）；数据库再加一道触发器，已封账月份的工资表、名单、补差记录在库的层面就写不进去（见 3.1 末尾）。
9. **封账有先后**（补充口径 D）。`history`、`already_withheld_cents` 只认已封账的月份，所以 `close_check` 多两条拦住的原因：同一税款所属期里工资月份在前的还没封账；本纳税年度里税款所属期在前的月份还在编辑中（3.6）。
10. **给界面显示用的结构都带工号和姓名。**薪酬标准、扣除记录、补差的清单，期初累计数的默认值和提醒，复算、粘贴预览的每一行，都是服务层把文字翻译好再交出去；界面不做"拿编号去对名称"的事（3.6）。
11. **补扣的金额在界面取负。**契约里 `back_deduct` 的金额必须是负数（3.1.7），服务层只按符号校验；界面上让使用者填"补扣多少"的正数，提交时由界面换成负数（3.6）。

### 1.6 开工前必须核实的事项（本次未核实）

1. **现行表 23 列的表头逐字文字。**本文和二期方案用的都是"固定工资""预发绩效"这类叫法（二期方案 2.2、5.2）；和表头原文是否一字不差，要由使用者拿脱敏副本确认。任务约束不允许打开 `data/`。
2. **扣缴端导出、导入文件的格式**（问题 24）：要经办人提供样例。
3. **预扣率表、专项附加扣除标准、减除费用标准的现行有效值。**二期方案 5.4 列的是它编写时核对的参考值，本次没有重新核对。
4. **法定节假日清单。**不足月按"在职计薪天数"折算要用（二期方案 5.3）；它是政策数据，由使用者录入，系统不预置。
5. **组件库"写剪贴板"的接口。**只有"读剪贴板"在验证工程里用过（`spikes/p0-validation/src/app.rs:643`）；"从表格复制回 Excel"不在第 1 步范围。
6. **GPUI Kit 1.0.0 上的人工中文输入法实测**（`AGENTS.md` 第 9 节）。工资表的备注要打中文，建议在 WP0 的小验证里请使用者顺手测一次。
7. **月计薪天数 21.75 的依据**（人社部发〔2025〕2 号）。二期方案 5.3 写明打开过原文；本次没有重新打开核对。
8. **现行表 O 列表头的原文**（修订版新增）。两个项目并成一列，导出表头要用原文（3.1.1 的 `export_header`）；预置时这一格先留空、导出时用项目的名称，拿到脱敏副本后由使用者改成原文（改数据）。

## 二、总体技术方案

### 2.1 新模块放在哪、叫什么、依赖方向

依赖方向不变：`hr-ui → hr-app → hr-domain`，`hr-app → hr-storage`（`AGENTS.md` 第 2 节；根 `Cargo.toml` 的 `[workspace]`）。新增的模块全部落在现有的四个 crate 里，不新增 crate、不新增依赖。

| crate | 新增的文件 | 要改的已有文件（都列在第四章的归属表里） | 说明 |
|---|---|---|---|
| `hr-domain` | `src/pay_model.rs`、`src/pay_rule.rs`、`src/payroll.rs`、`src/payroll_run.rs`、`src/tax.rs`、`src/snapshot.rs` | `src/lib.rs`（登记六个模块）、`src/model.rs`（编码常量、状态属性）、`src/money.rs`（两个取整函数）；WP1 只给 `src/roster.rs` 测试里的一处 `ItemAttrs` 字面量补 `pay: None`，之后 WP33（条件包）改它；WP36 改 `src/mask.rs`、`src/params.rs` | 纯逻辑。`hr-domain` 现在的 17 个模块里没有任何工资内容（`crates/hr-domain/src/lib.rs:12-28`） |
| `hr-storage` | `migrations/004_payroll.sql`、`src/repo/pay.rs` | `src/migrate.rs`、`src/repo/mod.rs`、`src/repo/dict.rs`、`src/lib.rs`、`tests/storage.rs` | 只做"存进去、读出来"，不做业务校验（`crates/hr-storage/src/repo/mod.rs:6`） |
| `hr-app` | `src/pay/` 目录下 16 个文件、`examples/reconcile.rs`、`tests/pay_*.rs` | `src/lib.rs`、`src/service.rs`、`src/sample.rs`（可另加 `src/sample/pay.rs`）、`examples/sample_db.rs`、`tests/service.rs`；`src/seed.rs`（WP1 先只补两处 `ItemAttrs` 字面量，WP4 再改）；WP33（条件包）改 `src/status.rs`、`src/records.rs`、`src/rosters.rs`、`src/import/` 下三个文件——`src/rosters.rs` 里导出要用的私有项，WP33 跳过时由 WP37 改成 `pub(crate)` | 用例按业务分文件，都是 `impl HrService`，同一期的做法（`crates/hr-app/src/service.rs:7-9`）。目录模块的写法一期已有先例（`src/import/`、`src/ocr/`） |
| `hr-ui` | `src/editable_grid.rs`、`src/pages/pay/` 目录下 16 个文件、`tests/pay_*.rs` | `src/lib.rs`、`src/nav.rs`、`src/pages/mod.rs`、`src/shell.rs`（只改 `go`）、`tests/a11y_ids.rs`、`tests/shell.rs`、`tests/table_heights.rs`；`src/support.rs` 接力（WP20 加 `Go` 的变体 → WP21 挪入 `export_dir` → WP26 加多选字段）；`src/pages/roster.rs`（WP21，只把 `export_dir` 挪走）；WP34 改员工档案和状态变动的三个界面文件；WP35 改 `src/pages/dictionary.rs`；WP36 改 `src/pages/parameters/structured.rs` | 页面照一期"`页面名.rs` + `页面名/view.rs`"拆，写完一个文件就编译一次（`AGENTS.md` 第 10 节） |
| `spikes` | `spikes/p0-validation/` 里新增的文件：`src/editable.rs`、`src/editable_main.rs`、`tests/editable_grid.rs` | 该工程的 `Cargo.toml`（加一个 `[[bin]]`）和 `src/lib.rs`（登记新模块），只在 WP0 | 小验证并进第 0 期的验证工程，不另起工程：`AGENTS.md` 第 3 节只对 `spikes/p0-validation` 开了 `unsafe` 的口子（`unsafe` 只许在它的 `src/win.rs`，WP0 复用那里现成的函数）。做完可以整体删除而不影响正式功能 |
| `docs` | `docs/phase2-dev/` 四个分册和验收记录、`docs/screenshots/phase2-*.png` | `docs/phase1-design.md`（只新开一节，WP42）；`AGENTS.md` 只允许改第 0 节的进度和第 10 节的新增踩坑 | — |

六个领域模块各管一件事：

| 模块 | 管什么 |
|---|---|
| `pay_model.rs` | 十张表对应的数据结构、枚举和编码常量（工号那样的新编号类型、工资项目的编码、新增的字典和操作类型编码） |
| `pay_rule.rs` | 带生效日期的参数：登记清单、校验、按月份取值、"按现行……填入"的参考值 |
| `payroll.rs` | 单人的公式：取哪一段薪酬标准、不足月折算、固定工资、预发绩效、固定发放额、工会经费、取整 |
| `tax.rs` | 个税：预扣率表、累计预扣、同一税款所属期多笔的合并、跨年重新起算 |
| `payroll_run.rs` | 整月计算：输入输出的结构、`calculate`（按先后顺序把各人的各项算出来）、同期多笔的提示 |
| `snapshot.rs` | 快照文档的编码与解码、复算与比对 |

**一个实现上的约束**：`define_id!` 是 `crates/hr-domain/src/model.rs:12-24` 里的局部宏，别的文件用不了。新编号类型要么定义在 `model.rs` 里，要么 WP1 在 `model.rs` 末尾加一行 `pub(crate) use define_id;`。由 WP1 决定，结果写进领域分册。

### 2.2 金额、比例、日期的类型

| 东西 | 领域层和服务层 | 库里 | 规矩 |
|---|---|---|---|
| 金额 | `i64`，单位"分" | `INTEGER` | 和一期一致（`crates/hr-storage/migrations/001_init.sql:2`、`:218`）。文本换"分"用现成的 `money::parse_cents`（`crates/hr-domain/src/money.rs:21-38`），显示用 `money::format_cents`（`:41-49`），写 Excel 用 `money::cents_to_yuan`（`:65-67`） |
| 比例 | `rust_decimal::Decimal` | `pay_rule.value_text`，十进制小数文本（如 `0.40`） | 非负、最多 4 位小数；上限由领域分册定。全程不用 `f32` / `f64`（红线 6） |
| 计算的中间值 | `Decimal` | — | **每个公式只在最后一步取整一次**：先乘除、最后 `money::decimal_to_cents`。禁止先取整再乘下一个比例 |
| 取整到元、到十元 | 整数"分"上的取整（`money::round_to_multiple`） | — | 四舍五入一律"五也进位"（远离零），和一期、和 Excel 的 `ROUND` 一致（`crates/hr-domain/src/money.rs:1-4`） |
| 日期 | `hr_domain::civil::Date`（jiff） | `TEXT`，`YYYY-MM-DD` | 同一期（`crates/hr-storage/src/repo/mod.rs:98-101`） |
| 年月 | 现成的 `hr_domain::dates::YearMonth`（`crates/hr-domain/src/dates.rs:11-16`） | `TEXT`，`YYYY-MM` | 同一期按月登记的日期（`001_init.sql:120-122`） |
| 工资月份、税款所属期 | 两个不同的新类型 `PayMonth`、`TaxPeriod`，都包着一个 `YearMonth` | `TEXT`，`YYYY-MM` | 故意不直接用 `YearMonth`：把工资月份当成累计月份是二期方案点名的最大风险（第 9 章），类型分开就传不错 |

时间戳沿用 `hr_domain::clock::now_text()`（`crates/hr-domain/src/clock.rs:11-22`）；"今天"当参数传进来，不在计算里读时钟。

### 2.3 错误类型

不新增错误类型，沿用三层现有的：

- 领域层：`DomainError`（带字段名的一条提示）和 `Issues`（多条错误与提醒），文字直接给使用者看（`crates/hr-domain/src/error.rs:11-16`、`:46-51`）。封账被拦住时的每一条原因是一条 `DomainError`，`field` 用 `close`。
- 存储层：`StorageError`（`crates/hr-storage/src/error.rs:9-41`）；"已有一条一样的"用 `is_unique_violation()` 识别后转成看得懂的话（`:53-58`）。
- 服务层：`AppError`（`crates/hr-app/src/error.rs:9-22`）。校验不过返回 `AppError::Issues`，界面按字段就地提示；一般性拒绝返回 `AppError::Message`。已封账月份被改时的提示是 `AppError::Message`，文字固定为"YYYY-MM 已于某日封账，更正请在之后的月份做补发或补扣"。

### 2.4 带生效日期的参数怎样统一取值

二期方案 5.8 说明了为什么要新加一张参数表：一期的 `app_parameter` 一个键只有一条、保存是覆盖写（`crates/hr-storage/src/repo/system.rs:45-67`），装不下"旧的一年一版、新的一年一版"。二期的做法：

- **登记**：`hr-domain` 的 `pay_rule.rs` 里有一张清单 `RULES`，每个参数登记键、名称、种类、按哪种月份取值、参考值、说明——和一期的 `params::PARAMS` 同一种做法（`crates/hr-domain/src/params.rs:52-205`）。键清单见 3.5。
- **存放**：`pay_rule` 表，一个键多条记录，每条带生效月份。
- **取值**：`pay_rule::effective(rules, key, month)` 取"生效月份不晚于 `month`"的最新一条。`month` 是哪种月份由参数的种类决定：工资规则按**工资月份**，个税参数按**税款所属期**（二期方案 5.8 的表）。社保参数按缴费月份，第 2 步再加这种归期，现在不留空枚举值（未用的枚举值会被 clippy 当成死代码）。
- **一次取齐**：`pay_rule::resolve(rules, pay_month, tax_period)` 把算一个月要用的全部参数按各自的归期取好，装成一个 `PayRuleSet`；缺哪一项就报"还没有设置××，请到工资规则里填入并核对"。计算只认 `PayRuleSet`，不自己查表。
- **必须有的单元测试**（二期方案 5.8）：1 月发放的 12 月工资表用旧的比例和旧的基数，2 月发放的 1 月工资表用新的。
- **和一期参数表的关系**：一期的 19 个参数不动。发薪日这类"改了就用新的"设置也放在 `pay_rule` 里（同一个机制，少一套做法），不往 `app_parameter` 里加。

### 2.5 迁移 004 的做法

- 新文件 `crates/hr-storage/migrations/004_payroll.sql`，登记进 `MIGRATIONS`（`crates/hr-storage/src/migrate.rs:12-16`）。**只追加**：只建十张表、索引、约束和封账用的触发器，**不改一期任何一张表的数据**（003 改过数据，那是因为有状态口径的变化；004 没有这种情况）。003 的文件头已经写明"以后的变化另写 004"（`003_review_fixes.sql:4`）。
- **迁移前自动备份沿用一期**，一行不用改：`Storage::open` 发现有待执行的迁移、且库不是空库时，先备份（`pre-migrate-` 开头）再迁移，备份做不成就不迁移（`crates/hr-storage/src/lib.rs:113-124`、`crates/hr-storage/src/backup.rs:19`）。迁移在一个事务里完成（`crates/hr-storage/src/migrate.rs:39-57`）。
- **预置数据不走迁移。**工资项目、三种新字典、五种新操作类型的预置放在 `hr-app` 的 `seed.rs`（同一期字典的做法：`apply` 空库做一次，`top_up` 每次启动按编码补缺，`crates/hr-app/src/seed.rs:423-443`；调用点在 `crates/hr-app/src/service.rs:413-415`）。
- **已有的库自动兼容**：老库里「在岗状态」的取值没有"工资口径"这个属性，领域层按编码给默认值（同一期名册口径的兜底写法，`crates/hr-domain/src/roster.rs:60-95`）；老库里掩码规则没有"银行卡号"一项，读出来按默认值（见 WP36）。
- **会被 004 打破的一期测试**（WP2 要改）：`crates/hr-storage/tests/storage.rs:419-423` 断言"从 002 升上来执行了 `[3]`"，加了 004 之后是 `[3, 4]`；同文件 `:492` 起的 003 测试同理。`a_fresh_database_is_created_with_every_table`（`:212-259`）用的是"包含"判断，不会坏，要把十张新表加进清单。

### 2.6 快照里存什么、怎样复算

二期方案 5.7 定了原则；落地如下：

- **存的时机**：封账那一刻，一人一行写进 `pay_snapshot`。编辑中的月份每次计算只把"这次用到的参数版本"记在月份上（`pay_period.rule_versions_json`），不存完整快照。
- **每一行存三样**：`document_json`（算这个人用到的**全部输入**，自包含）、`result_json`（封账那一刻他的每一项金额）、`appendix_json`（封账以后追加的记录，初始为空数组）。
- **输入里有什么**（`snapshot::SnapshotDoc`）：格式版本号；工资月份、税款所属期；当时的工资项目和各自的属性；当时用到的每一个参数的生效月份和值；这个人的工号、姓名、部门名称、名单口径、薪酬标准取的是哪一段（编号、生效月份、金额）、不足月的在职起止、每一项手工录入的数、本月落到他名下的一次性发放和补差、本期认领的扣除额合计（`extra_deduction_cents`；扣除记录本身不进快照）、被按扣缴端的数改过的计算项（`overrides`）、期初累计数、本纳税年度截至上一期的累计数、同一税款所属期里别的工资月份已经计掉的数、封账前录入的扣缴端税额。**不存身份证号**（导出时按当时的选择从档案取）。
- **复算**：`snapshot::replay` 把 `document_json` 解码，交给和算薪**同一个** `calculate`，把结果和 `result_json` 逐项比，应当完全一样。服务层提供 `replay_period` 给界面"复算核对"用。
- **守住"以后改了程序，旧快照重算的结果必须不变"**：`crates/hr-domain/src/snapshot.rs` 里带一份编造的快照样例和期望结果，单元测试每次都重算一遍；公式确实要变时，升格式版本号并同步更新样例，评审时看得见。
- **封账后追加的东西**只往 `appendix_json` 里加（更正过的发放日期、封账后发现的差异的处理记录），不碰 `document_json` 和 `result_json`。补发补扣本身是 `pay_adjustment` 里挂在**之后**那个月份上的记录，不改原来月份的任何东西。
- **快照里的日期和年月一律写成文本**（修订版新增）：工作区没有开 jiff 的 `serde` 特性（一期有意不开，`crates/hr-domain/src/model.rs:424`），`Date`、`YearMonth`（连带 `PayMonth`、`TaxPeriod`）在会序列化的结构里用 `YYYY-MM-DD`、`YYYY-MM` 的文本适配，不改 `dates.rs`、不开特性；十个编号类型由 `define_id!` 派生 `Serialize, Deserialize`（WP1 在 `model.rs` 里改）。

### 2.7 封账怎样拦住修改（红线 4）

- 月份的状态只有三个：`open`（编辑中）、`closed`（已封账）、`voided`（误建作废，只做标记不删除）。
- **第一道（服务层）**：`hr-app` 的 `pay/mod.rs` 里只有一个函数 `ensure_editable(conn, period_id)`，所有会写 `pay_member`、`pay_entry`、`pay_adjustment`、扣缴端税额的用例在开事务之后第一件事就是调它。评审清单里逐个用例核对（第五章）。
- **第二道（数据库）**：004 里给 `pay_member`、`pay_entry`、`pay_adjustment` 各建一组触发器，所属月份**不是编辑中**（已封账或已作废）时 `INSERT` / `UPDATE` / `DELETE` 一律 `RAISE(ABORT, ...)`。`pay_snapshot` 只拦 `INSERT`（追加说明要 `UPDATE`）；`pay_period` 只拦一种修改：把 `closed` 改成别的状态（封账本身、更正发放日期改的是别的列或别的字段，不拦）。封账的顺序是"写结果 → 写快照 → 把状态改成 closed"，所以不会被自己拦住。两道都要有：存储与服务分册可以把触发器的写法细化，但不能省掉。
- **不锁输入的日期段**（默认口径问题 28）：薪酬标准、扣除记录的新日期段可以落在已封账的月份；已封账月份不重算；服务层在保存这类记录时算出"落在已封账月份"并返回提示语，界面照二期方案 5.6 的两句话显示、不拦。
- 没有"解除封账"的入口、按钮或服务方法。

### 2.8 一期代码：哪些直接复用、哪些要改

**直接复用、一行不改**：

| 一期的东西 | 位置 | 二期怎么用 |
|---|---|---|
| 服务骨架：`HrService`、`Context`、`transaction` / `read` / `audit` | `crates/hr-app/src/service.rs:75-82`、`:490-534` | 新用例都在 `impl HrService` 里；写日志用 `self.audit` |
| 先备份再开事务 | `crates/hr-app/src/system.rs:321-337`（`guarded_transaction`） | 批量导入薪酬标准、扣除记录时用 |
| 不可逆操作的确认框、原因表单、出错提示 | `crates/hr-ui/src/support.rs:117`（`confirm`）、`:158`（`impact_block`）、`:356`（`ReasonForm`） | 封账、作废月份、按扣缴端的数改 R |
| 表格铺满与列宽、通用表格 | `crates/hr-ui/src/table_fit.rs:222`（`host`）、`crates/hr-ui/src/grid.rs:261-306` | 薪酬标准、个税资料、规则等列表页 |
| 系统参数页的结构化编辑器（退休年龄表、流转表） | `crates/hr-ui/src/pages/parameters/structured.rs` | 税率表编辑器照它的写法做；它是 `parameters` 模块私有的，要复用得先抽出来，或者在新页面里照着另写——界面分册决定 |
| Excel 写出的做法（样式、列宽、合并、冻结表头） | `crates/hr-app/src/rosters.rs:260-415` | 导出工资表、工资条照它写。注意那里的 `Styles`、`write_workbook`、`with_extension`、`column_width`、`yuan` 都是私有项，不能"一行不改直接用"——可见性的改法见下面的表 |
| "预览 → 确认 → 备份 → 写入"的导入流程 | `crates/hr-app/src/import/mod.rs:192-215` | 薪酬标准批量导入、扣除记录导入 |
| 员工是否在职的判断、变动履历 | `crates/hr-domain/src/employment.rs:15-30`、`crates/hr-storage/src/repo/records.rs:497-566` | 取名单、算不足月的在职起止 |
| 操作日志表、字典表 | `001_init.sql:73-90`、`:292-303` | 新增的操作类型、字典类型往里加 |

**要改的一期代码**（各自单列成工作包，影响的测试写在第四章）：

| 改动 | 工作包 | 动到的文件 | 会影响的现有测试 |
|---|---|---|---|
| 导航："工资"组加四个页面、去掉"第 2 期"的灰标；`Go` 多一个变体 `Go::SalaryStandard(EmployeeId)`（从员工详情跳到薪酬标准并选中那个人） | WP20 | `crates/hr-ui/src/nav.rs`、`src/pages/mod.rs`、`src/shell.rs`（只改 `go`）、`src/support.rs`（只给 `Go` 加变体）、`tests/a11y_ids.rs` | `crates/hr-ui/tests/shell.rs:283-309`（六个一级组都在，仍成立）；`:314-345`（组织与岗位排第 2 位，仍成立——只往"工资"组里加二级项，一级顺序不变）；`Go::StatusChange` 现有的用法（`crates/hr-ui/src/pages/employees/actions.rs:595`）不变 |
| `ItemAttrs` 加了 `pay` 字段之后补齐三处完整的字面量 | WP1 | `crates/hr-domain/src/roster.rs`（`:1043-1046`，测试里的一处）、`crates/hr-app/src/seed.rs`（`:40-43`、`:59-62`）——各补一行 `pay: None`，不改别的 | 没有。不补的话 `hr-domain`、`hr-app` 编译不过，WP1 之后到 WP4、WP33 做完之前 clippy 的硬门禁一直过不去，所以由 WP1 一并补 |
| 界面的公共小函数 | WP20 → WP21 → WP26 接力 | `crates/hr-ui/src/support.rs`（WP20 给 `Go` 加变体；WP21 把一期名册页私有的 `export_dir`〔`crates/hr-ui/src/pages/roster.rs:88`〕挪进来；WP26 加多选字段 `pick_many_field`）、`src/shell.rs`（只改 `go`）、`src/pages/roster.rs`（只把 `export_dir` 挪走，改为调用 `support::export_dir`） | `crates/hr-ui/tests/roster_pages.rs` 的名册导出测试（行为不变时仍成立；它不在任何包的文件清单里，不需要改） |
| 导出要用的 Excel 私有项改成 `pub(crate)` | WP33 做了就由 WP33 顺手改；WP33 跳过时由 WP37 改 | `crates/hr-app/src/rosters.rs`——只改 `Styles`（`:261`）、`write_workbook`（`:293`）、`with_extension`（`:249`）、`column_width`（`:90`）、`yuan`（`:107`）的可见性，不改逻辑；`write_workbook` 固定先写标题行这一点不动，工资表（表头在第 1 行）由 WP37 另写一个不带标题行的小函数或加一个参数，写法由服务分册定 | `crates/hr-app/tests/service.rs` 里名册导出的测试（只改可见性时仍成立） |
| 内退生活费改由薪酬标准来（领域与服务） | WP33（条件包） | `crates/hr-domain/src/roster.rs`、`crates/hr-app/src/status.rs`、`records.rs`、`rosters.rs`、`import/normalize.rs`、`import/validate.rs`、`import/write.rs` | `crates/hr-domain/src/roster.rs:1345` 的内退名册测试（两个金额改为从外部传入）；`crates/hr-app/tests/service.rs:1899-1900`（导入内退名册后两个金额仍在内退信息表上，按设计应当不变——若要变，先在评审里说明） |
| 内退生活费改由薪酬标准来（界面） | WP34（条件包） | `crates/hr-ui/src/pages/employees/records.rs`、`panes.rs`、`crates/hr-ui/src/pages/status_change/form.rs` | `crates/hr-ui/tests/people_pages.rs` 的状态变动各测试（`:140`、`:270`、`:354`、`:481`；办内退的表单字段变化时） |
| 在岗状态的"工资口径"属性可以在字典页改 | WP35 | `crates/hr-ui/src/pages/dictionary.rs`（可加一个新文件） | `crates/hr-ui/tests/shell.rs:600`、`:844`、`:912` 的字典页测试（表单多一块，原有字段编号不变时仍成立） |
| 掩码规则加银行卡号 | WP36 | `crates/hr-domain/src/mask.rs`、`params.rs`、`crates/hr-ui/src/pages/parameters/structured.rs` | `crates/hr-domain/src/params.rs:453-467`（结构体字面量要多写一个字段）、`crates/hr-domain/src/mask.rs` 的测试、`crates/hr-ui/tests/retirement.rs:301`（结构化编辑器的测试，只碰退休年龄表，应当不变） |
| 预置：三种字典、五种操作类型、工资项目 | WP4 | `crates/hr-app/src/seed.rs`、`service.rs`（**`service.rs:436` 那行固定的时间戳不要改**：演示库的月份和全部工资相关测试的期望值都跟着它，`crates/hr-app/src/service.rs:436`） | `crates/hr-app/tests/service.rs:145-177`（断言预置 20 种字典，变成 23） |
| 字典合并时改写引用 | WP2 | `crates/hr-storage/src/repo/dict.rs`（`REFERENCES` 加两行） | `crates/hr-storage/tests/storage.rs:705` 的合并测试不受影响 |

## 三、共享契约

这一章是各层设计师的依据：字段名、类型、约束、函数签名、用例签名。各分册可以增加**私有**的辅助函数和内部结构，但本章列出的名字、类型和语义不能擅改；确有必要时先改本章，再改代码。

### 3.1 十张表

**共同的约定**（同一期，`crates/hr-storage/migrations/001_init.sql:1-4`）：

- 主键一律 `id INTEGER PRIMARY KEY`。
- 外键写成 `REFERENCES 表 (id)`；打开库时外键检查是开着的（`crates/hr-storage/src/lib.rs:98`），引用不存在的记录会被库拒绝。
- 日期 `TEXT`，`YYYY-MM-DD`；年月 `TEXT`，`YYYY-MM`；时间戳 `TEXT`，`YYYY-MM-DD HH:MM:SS`。
- 金额 `INTEGER`，单位"分"；可空的金额为 `NULL`，表示"没填"。
- 布尔用 `INTEGER`（0 / 1）；枚举存英文编码（`snake_case`）；结构化的内容存 JSON 文本。
- 每张表带 `created_at`、`updated_at`（`NOT NULL`），关键表另带 `created_by`、`updated_by`（`TEXT NOT NULL DEFAULT ''`）；唯一的例外是 `pay_snapshot`（它写进去之后不改，见 3.1.10）。
- 作废用 `voided INTEGER NOT NULL DEFAULT 0`，不物理删除（红线 2）；唯一约束一律写成"未作废的里面唯一"（`WHERE voided = 0`），同一期离职、内退记录的做法（`003_review_fixes.sql:26-31`）。

下面每张表之后列主键、外键、唯一约束和索引。建表的 SQL 由存储与服务分册写，名字以本章为准。

#### 3.1.1 `pay_item` —— 工资项目及其属性

预置成现行表的样子（预置清单见 3.4），使用者可以增改、停用。

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `PayItemId` | |
| `code` | TEXT NOT NULL | `String` | 程序用的稳定编码（如 `fixed_wage`），预置后不再改；界面上不显示 |
| `name` | TEXT NOT NULL | `String` | 列名，用 HR 的日常用语，可改 |
| `kind` | TEXT NOT NULL | `PayItemKind` | 种类，存数据字典「工资项目类别」的编码：`input`（输入）/ `earning`（发放项）/ `deduction`（扣款项）/ `subtotal`（小计）/ `text`（文字） |
| `source` | TEXT NOT NULL | `PaySource` | 数值来源：`employee`（从档案带过来）/ `standard`（薪酬标准）/ `manual`（手工录入）/ `formula`（按公式算） |
| `formula` | TEXT | `Option<PayFormula>` | 公式槽（见 3.4）；非计算项为空 |
| `in_gross` | INTEGER NOT NULL DEFAULT 0 | `bool` | 是否计入应发工资（J） |
| `in_social_total` | INTEGER NOT NULL DEFAULT 0 | `bool` | 是否计入"代扣代缴社保公积金合计"（Q） |
| `tax_attribute` | TEXT NOT NULL DEFAULT 'none' | `TaxAttribute` | `none`（与计税无关）/ `taxable`（计入应税收入）/ `pre_tax_insurance`（税前扣除的三险一金个人部分）/ `other_deduction`（其他扣除） |
| `in_union_base` | INTEGER NOT NULL DEFAULT 0 | `bool` | 是否计入工会经费基数 |
| `rounding` | TEXT NOT NULL DEFAULT 'cent' | `Rounding` | 取整方式：`cent`；`yuan:half_up`、`yuan:floor`、`yuan:ceil`；`ten_yuan:` 同样三种 |
| `export_column` | TEXT NOT NULL DEFAULT '' | `String` | 导出时对应现行表的列字母（B～W）；空表示不导出。两个项目可以对应同一列（大病医疗并入医疗那一列） |
| `export_header` | TEXT NOT NULL DEFAULT '' | `String` | 导出时的表头文字；空着用 `name`。两个项目并成一列时由排在前的项目提供表头（修订版新增，交付分册问题 4） |
| `sort_order` | INTEGER NOT NULL DEFAULT 0 | `u32` | 显示顺序 |
| `status` | TEXT NOT NULL DEFAULT 'active' | `ItemStatus` | `active` / `inactive`（停用；历史数据仍显示原名称） |
| `builtin` | INTEGER NOT NULL DEFAULT 0 | `bool` | 预置且程序依赖的项目：不能停用；编码、种类、来源、公式不能改；其余（名称、顺序、是否计入应发、计税属性、取整方式、导出列）可改 |
| `note` | TEXT NOT NULL DEFAULT '' | `String` | 说明 |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；`UNIQUE (code)`；`UNIQUE (formula) WHERE formula IS NOT NULL AND status = 'active'`（同一个公式在启用的项目里只能有一个，否则 J、R 就有两种算法）。

#### 3.1.2 `pay_rule` —— 带生效日期的规则参数

同一个键可以有多条，每条是一个版本。

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `PayRuleId` | |
| `rule_key` | TEXT NOT NULL | `String` | 参数的键，必须是 `pay_rule::RULES` 里登记过的（3.5） |
| `effective_from` | TEXT NOT NULL | `YearMonth` | 从哪个月起管用（`YYYY-MM`）。比的是"这一类参数按哪种月份取值"的那种月份（2.4） |
| `value_text` | TEXT NOT NULL | `String` | 值：比例写成十进制小数文本（`0.40`），金额写成元（`5000.00`），结构化的写 JSON，取整方式写 `yuan:half_up` |
| `note` | TEXT NOT NULL DEFAULT '' | `String` | 说明（例如依据哪份文件） |
| `voided` | INTEGER NOT NULL DEFAULT 0 | `bool` | 作废（登记错了的版本） |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；`UNIQUE (rule_key, effective_from) WHERE voided = 0`；索引 `(rule_key)`。没有外键（键的合法性由领域层校验）。

#### 3.1.3 `salary_standard` —— 薪酬标准

某人自某月起按哪一种发法、金额多少。一个人可以有多段。

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `SalaryStandardId` | |
| `employee_id` | INTEGER NOT NULL REFERENCES employee (id) | `EmployeeId` | |
| `method` | TEXT NOT NULL | `PayMethod` | `annual`（年薪制）/ `monthly`（固定月金额） |
| `effective_from` | TEXT NOT NULL | `YearMonth` | 生效月份，一律是某月的 1 日（二期方案 5.3） |
| `effective_to` | TEXT | `Option<YearMonth>` | 截止月份（含）；空表示一直有效 |
| `amount_cents` | INTEGER NOT NULL | `i64` | 年薪制：年度薪酬（税前、含年终部分、不含单位缴费）；固定月金额：每月金额。不能为负 |
| `source` | TEXT NOT NULL DEFAULT 'manual' | `StandardSource` | `manual`（手工登记或导入）/ `early_retirement`（办内退时由内退信息表的税前数自动生成） |
| `note` | TEXT NOT NULL DEFAULT '' | `String` | |
| `voided` | INTEGER NOT NULL DEFAULT 0 | `bool` | |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；外键 `employee_id`；`UNIQUE (employee_id, effective_from) WHERE voided = 0`；索引 `(employee_id)`。同一个人的各段**不能在时间上重叠**——由领域层 `payroll::check_segments` 校验（唯一约束管不了区间重叠）。新的一段接在现行一段后面时，服务层把旧的一段截止到新开始的上一个月（二期方案 3.2 的简化版重叠处理）。

#### 3.1.4 `pay_period` —— 工资月份

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `PayPeriodId` | |
| `month` | TEXT NOT NULL | `PayMonth` | 工资月份（劳动对应的月份），一月一期，`YYYY-MM` |
| `planned_pay_date` | TEXT NOT NULL | `Date` | 计划发放日期。新建月份时填；封账时写成 `close_period` 传进来的那个日期（3.6；修订版新增），之后不再改；更正的是 `actual_pay_date` |
| `actual_pay_date` | TEXT | `Option<Date>` | 实际发放日期；和计划的不一样时在封账后更正，没更正过为空 |
| `tax_period` | TEXT NOT NULL | `TaxPeriod` | 税款所属期（`YYYY-MM`）。新建时按计划发放日期带出，可以改 |
| `status` | TEXT NOT NULL DEFAULT 'open' | `PeriodStatus` | `open`（编辑中）/ `closed`（已封账）/ `voided`（误建作废） |
| `void_reason` | TEXT NOT NULL DEFAULT '' | `String` | 作废原因，作废时必填 |
| `voided_at`、`voided_by` | TEXT NOT NULL DEFAULT '' | `String` | |
| `calculated_at` | TEXT | `Option<String>` | 最近一次计算的时间；没算过为空 |
| `calculated_by` | TEXT NOT NULL DEFAULT '' | `String` | |
| `rule_versions_json` | TEXT NOT NULL DEFAULT '' | `String` | 最近一次计算用到的参数版本（键 → 生效月份和值，JSON）；封账时定稿 |
| `closed_at`、`closed_by` | TEXT NOT NULL DEFAULT '' | `String` | 封账的时间和操作人 |
| `close_note` | TEXT NOT NULL DEFAULT '' | `String` | 封账说明（例如没法在封账前拿到扣缴端数的原因） |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；`UNIQUE (month)`；索引 `(tax_period)`、`(status)`。

#### 3.1.5 `pay_member` —— 每个工资月份里的人员名单

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `PayMemberId` | |
| `period_id` | INTEGER NOT NULL REFERENCES pay_period (id) | `PayPeriodId` | |
| `employee_id` | INTEGER NOT NULL REFERENCES employee (id) | `EmployeeId` | |
| `pay_method` | TEXT NOT NULL | `PayMethod` | 名单口径"按哪一种发法"，取名单时带出：这个人现行薪酬标准的发法；没有薪酬标准时按「在岗状态」的工资口径（`annual` / `monthly`） |
| `included` | INTEGER NOT NULL DEFAULT 1 | `bool` | 本月是否计发 |
| `off_reason` | TEXT NOT NULL DEFAULT '' | `String` | 不计发的原因，存数据字典「不计发原因」的编码；`included = 0` 时必填 |
| `off_note` | TEXT NOT NULL DEFAULT '' | `String` | 补充说明 |
| `joined_by` | TEXT NOT NULL DEFAULT 'rule' | `JoinSource` | `rule`（按状态的规则带出）/ `manual`（手工加入） |
| `active` | INTEGER NOT NULL DEFAULT 1 | `bool` | 还在名单里。"重新取名单"后不再符合条件的人置 0，不删除；他的手工项留着但不参与计算和导出 |
| `department_id` | INTEGER REFERENCES department (id) | `Option<DepartmentId>` | 取名单时算出的"这个月月末所在的部门"（二期方案 6.4） |
| `agent_tax_cents` | INTEGER | `Option<i64>` | 本期在扣缴端算出的税额（录入或导入）；没录为空。**它属于税款所属期**：同一期有几份工资表时录在**后一笔**上（二期方案 7.3） |
| `agent_tax_at`、`agent_tax_by`、`agent_tax_source` | TEXT NOT NULL DEFAULT '' | `String` | 录入的时间、人、来源（`typed` / `imported`） |
| `negative_note` | TEXT NOT NULL DEFAULT '' | `String` | 实发为负时手工处理的说明（二期方案 5.6 的第二种办法） |
| `created_at`、`updated_at`、`updated_by` | | | |

键：主键 `id`；外键 `period_id`、`employee_id`、`department_id`；`UNIQUE (period_id, employee_id)`；索引 `(employee_id)`。

#### 3.1.6 `pay_entry` —— 每人每项的金额

手工录入的和算出来的都存这里。

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `PayEntryId` | |
| `member_id` | INTEGER NOT NULL REFERENCES pay_member (id) | `PayMemberId` | |
| `item_id` | INTEGER NOT NULL REFERENCES pay_item (id) | `PayItemId` | |
| `amount_cents` | INTEGER | `Option<i64>` | **生效的值**：手工项是录入的数，计算项是算出来的数，R 被按扣缴端的数改过时是扣缴端的数。文字项为空 |
| `system_cents` | INTEGER | `Option<i64>` | 系统自己算出来的数；只有被手工改过的计算项（`origin = override`）才和 `amount_cents` 不同 |
| `text_value` | TEXT NOT NULL DEFAULT '' | `String` | 文字项（备注）的内容 |
| `origin` | TEXT NOT NULL DEFAULT 'manual' | `EntryOrigin` | `manual`（手工录入）/ `calculated`（系统写入：来源是**公式或薪酬标准**的项目，年度薪酬也在内）/ `override`（计算项被手工改过；第 1 步只有 R） |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；外键 `member_id`、`item_id`；`UNIQUE (member_id, item_id)`。从档案带过来的项目（工号、姓名、部门、身份证号）和序号**不存**，显示和导出时现取。

#### 3.1.7 `pay_adjustment` —— 一次性发放、补发、补扣

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `PayAdjustmentId` | |
| `period_id` | INTEGER NOT NULL REFERENCES pay_period (id) | `PayPeriodId` | 发放在哪个工资月份（必须是编辑中的月份） |
| `employee_id` | INTEGER NOT NULL REFERENCES employee (id) | `EmployeeId` | |
| `kind` | TEXT NOT NULL | `AdjustmentKind` | `one_off`（一次性发放）/ `back_pay`（补发）/ `back_deduct`（补扣）/ `tax_difference`（税款差额，补充口径 C；修订版新增） |
| `amount_cents` | INTEGER NOT NULL | `i64` | 带符号：正数是发，负数是扣（二期方案 5.6）。`back_pay` 必须为正，`back_deduct` 必须为负，`one_off` 不能为 0；`tax_difference` 可正可负：正数是退还多扣的税款，负数是补收少扣的税款 |
| `tax_method` | TEXT NOT NULL | `TaxMethod` | `merged`（并入当月）/ `separate`（单独计税，视问题 2）/ `none`（不计税；`tax_difference` 固定是它） |
| `category` | TEXT NOT NULL DEFAULT '' | `Option<NoTaxCategory>` | 不计税时的名目：`reissue`（退票重发）/ `refund_tax`（退还多扣的税款）/ `collect_tax`（补收少扣的税款）/ `arrears`（补扣欠扣）；`tax_method = none` 时必填，否则为空。领域层是 `Option`，库里用空串表示"没有"（修订版改） |
| `in_gross` | INTEGER NOT NULL DEFAULT 0 | `bool` | 是否计入应发（默认不计，二期方案 5.3）。不计税的记录和税款差额一律为 0 |
| `in_union_base` | INTEGER NOT NULL DEFAULT 0 | `bool` | 是否计入工会经费基数（默认不计）。不计税的记录和税款差额一律为 0 |
| `reason` | TEXT NOT NULL | `String` | 原因，必填 |
| `origin_period_id` | INTEGER REFERENCES pay_period (id) | `Option<PayPeriodId>` | 关联的原月份；补发、补扣必填且不能是本月，一次性发放可空；`tax_difference` 必填且必须是一个**已封账**的月份 |
| `voided` | INTEGER NOT NULL DEFAULT 0 | `bool` | 登记错了可以作废，但所属月份已封账的不能（由触发器拦） |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；外键 `period_id`、`employee_id`、`origin_period_id`；索引 `(period_id)`、`(employee_id)`、`(origin_period_id)`。

**税款差额怎样起作用**（补充口径 C；修订版新增）：它挂在**编辑中**的月份上（本月或之后），所以不受原月份封账的影响、触发器不拦。计算时它和"不计税"的补差一样只进实发工资（3.3 第 10 步）：不进应发、不进累计收入、不进工会经费基数。装配以后各月的个税累计时，原月份的已预扣税额 = 那个月存下的 R − 挂在它上面的、没作废的税款差额的金额之和（3.3 的 `TaxHistory`，装配在 WP9）；同期的前几笔也照样更正 `already_withheld_cents`。作废一笔税款差额（它的所属月份还在编辑中时）累计自动变回去；已作废月份里的记录不算。

#### 3.1.8 `tax_deduction` —— 专项附加扣除、其他扣除

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `TaxDeductionId` | |
| `employee_id` | INTEGER NOT NULL REFERENCES employee (id) | `EmployeeId` | |
| `kind` | TEXT NOT NULL | `String` | 存数据字典「扣除项目」的编码（3.8） |
| `amount_cents` | INTEGER NOT NULL | `i64` | **每月**扣除金额，不能为负 |
| `start_month` | TEXT NOT NULL | `TaxPeriod` | 起始的税款所属期（`YYYY-MM`） |
| `end_month` | TEXT | `Option<TaxPeriod>` | 结束的税款所属期（含）；空表示一直有效 |
| `note` | TEXT NOT NULL DEFAULT '' | `String` | |
| `voided` | INTEGER NOT NULL DEFAULT 0 | `bool` | |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；外键 `employee_id`；`UNIQUE (employee_id, kind, start_month) WHERE voided = 0`；索引 `(employee_id)`。同一个人同一种扣除的各段不能重叠——领域层校验。

#### 3.1.9 `tax_opening` —— 个税期初累计数

启用不在年度第一个税款所属期时，每人录入"本年度截至上一期"的累计数（二期方案 5.4）。只在启用时用。

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `TaxOpeningId` | |
| `employee_id` | INTEGER NOT NULL REFERENCES employee (id) | `EmployeeId` | |
| `tax_year` | INTEGER NOT NULL | `i16` | 纳税年度 |
| `as_of_month` | TEXT NOT NULL | `TaxPeriod` | 截至哪个税款所属期（含这一期） |
| `cumulative_income_cents` | INTEGER NOT NULL DEFAULT 0 | `i64` | 累计收入 |
| `cumulative_special_deduction_cents` | INTEGER NOT NULL DEFAULT 0 | `i64` | 累计专项扣除（三险一金个人部分） |
| `cumulative_extra_deduction_cents` | INTEGER NOT NULL DEFAULT 0 | `i64` | 累计专项附加扣除和其他扣除 |
| `cumulative_tax_cents` | INTEGER NOT NULL DEFAULT 0 | `i64` | 累计已预扣预缴税额 |
| `months_employed` | INTEGER NOT NULL DEFAULT 0 | `u32` | 截至这一期的任职受雇月份数（减除费用按它算）；系统按入职日期估一个默认值，可改 |
| `source` | TEXT NOT NULL DEFAULT 'typed' | `String` | `typed` / `imported` |
| `note` | TEXT NOT NULL DEFAULT '' | `String` | |
| `created_at`、`updated_at`、`created_by`、`updated_by` | | | |

键：主键 `id`；外键 `employee_id`；`UNIQUE (employee_id, tax_year)`。没有 `voided`：录错了直接改这一条（它是"截至某期的数"，不是流水）。

#### 3.1.10 `pay_snapshot` —— 封账月份的快照

| 字段 | SQLite | 领域层 | 说明与约束 |
|---|---|---|---|
| `id` | INTEGER PRIMARY KEY | `SnapshotId` | |
| `period_id` | INTEGER NOT NULL REFERENCES pay_period (id) | `PayPeriodId` | |
| `employee_id` | INTEGER NOT NULL REFERENCES employee (id) | `EmployeeId` | |
| `document_json` | TEXT NOT NULL | `String` | 算这个人用到的全部输入（2.6），自包含；结构见 3.3 的 `SnapshotDoc` |
| `result_json` | TEXT NOT NULL | `String` | 封账那一刻他的每一项金额（`PayLineResult`） |
| `appendix_json` | TEXT NOT NULL DEFAULT '[]' | `String` | 封账以后追加的记录（JSON 数组），只往里加 |
| `taken_at`、`taken_by` | TEXT NOT NULL | `String` | 封账的时间和操作人 |

键：主键 `id`；外键 `period_id`、`employee_id`；`UNIQUE (period_id, employee_id)`；索引 `(employee_id)`。没有 `updated_at`：快照写进去之后 `document_json`、`result_json` 不再改。

#### 3.1.11 封账用的触发器（必做，写法由存储与服务分册定）

- `pay_member`、`pay_entry`、`pay_adjustment` 三张表各一组：`BEFORE INSERT` / `UPDATE` / `DELETE`，当所属月份的状态**不是 `open`**（已封账或已作废）时 `RAISE(ABORT, ...)`（修订版按存储与服务分册的建议：已作废的月份同样不该再写）。三张表都只看"所属月份"：`pay_member`、`pay_adjustment` 看 `period_id`，`pay_entry` 经 `pay_member.period_id` 找。`pay_adjustment.origin_period_id` 指向的原月份已封账**不影响**——补差本来就挂在后面的月份上。
- `pay_snapshot`：只拦 `INSERT`（往已封账月份追加行）和 `DELETE`；`UPDATE` 放行，因为要往 `appendix_json` 里追加。
- `pay_period`：`BEFORE UPDATE`，`OLD.status = 'closed'` 而 `NEW.status <> 'closed'` 时 `RAISE(ABORT, ...)`——在库的层面堵死"解除封账"（修订版新增，存储与服务分册的建议）。
- 存储层的测试要证明：月份是 `closed` 时，直接用 SQL 写这三张表会被拒绝；`open` 时不受影响；把 `closed` 改回 `open` 被拒绝。

### 3.2 hr-domain 的核心类型

和表一一对应的结构（`PayItem`、`PayRule`、`SalaryStandard`、`PayPeriod`、`PayMember`、`PayEntry`、`PayAdjustment`、`TaxDeduction`、`TaxOpening`、`PaySnapshot`）字段同 3.1，不重复；都放在 `pay_model.rs`，带 `Debug, Clone, PartialEq, Eq`，并实现 `as_str()` / `parse()` / `label()`（同一期 `ItemStatus` 的写法，`crates/hr-domain/src/model.rs:51-84`）。快照要序列化的那几个结构另加 `Serialize, Deserialize`（`hr-domain` 已经依赖 `serde`、`serde_json`）。十个编号类型由 `define_id!`（`crates/hr-domain/src/model.rs:12-24`）统一派生 `Serialize, Deserialize`，WP1 只改这一处宏；`Date`、`YearMonth`（`crates/hr-domain/src/dates.rs:11-12`）不派生，会进快照的结构里用文本适配（2.6）。

除表结构之外的核心类型：

```rust
/// 工资月份：劳动对应的月份。和税款所属期是两种东西，故意不共用一个类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PayMonth(pub YearMonth);
impl PayMonth {
    pub fn new(year: i16, month: i8) -> Option<Self>;
    pub fn of(date: Date) -> Self;                 // 某一天所在的月
    pub fn parse(text: &str) -> Option<Self>;      // YYYY-MM
    pub fn display(self) -> String;                // "2027-01"
    pub fn first_day(self) -> Option<Date>;
    pub fn last_day(self) -> Option<Date>;
    pub fn previous(self) -> Option<Self>;
    pub fn next(self) -> Option<Self>;
}

/// 税款所属期：这笔工资在个税申报里算哪个月，按发放日期归并到"年-月"。derive 同 PayMonth。
pub struct TaxPeriod(pub YearMonth);
impl TaxPeriod {
    /* 同上，另加（修订版把界面分册要用的 of 写明）： */
    pub fn of(date: Date) -> Self;                  // 某一天所在的税款所属期
    pub fn tax_year(self) -> i16;                  // 纳税年度
    pub fn is_first_of_year(self) -> bool;         // 是不是这个纳税年度的第一个税款所属期（1 月）
}

/// 挂在数据字典「在岗状态」取值上的工资口径：这个人进不进工资表、按哪一种发法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PayPolicy { Annual, Monthly, Excluded }
/// 取值上没挂这个属性时按编码给的默认口径：在岗 → 年薪制；待岗、内退 → 固定月金额；未入职、离职、退休 → 不进。
pub fn default_policy(status_code: &str) -> PayPolicy;
```

`ItemAttrs`（`crates/hr-domain/src/model.rs:188-195`）加一个字段 `pub pay: Option<PayPolicy>`。它是 `Copy` 的，所以 `PayPolicy` 也必须是 `Copy`；旧库里存的属性 JSON 没有这一项，serde 读成 `None`（`Option` 字段缺省即可），再由 `default_policy` 兜底。加了字段之后，仓库里三处不带 `..Default::default()` 的完整字面量要同时补上 `pay: None`，否则编译不过：`crates/hr-domain/src/roster.rs:1043-1046`（测试里）、`crates/hr-app/src/seed.rs:40-43`、`:59-62`。这三处由 WP1 改（修订版新增；`ItemAttrs` 本身派生了 `Default`，`crates/hr-domain/src/model.rs:189`）。

`model.rs` 里新增的编码常量（3.8 列了清单）：字典类型 `pay_item_category`、`deduction_kind`、`pay_off_reason`；操作类型 `calculate`、`close_period`、`tax_check`、`adjust`、`replay`；对象种类十张表的名字加 `salary_standard`。另在它的 `codes` 模块（`crates/hr-domain/src/model.rs:574`）里加一个子模块 `pay_item`，只有常量 `CUSTOM_PREFIX = "custom_"`——服务层给新增的工资项目起编码用的前缀（3.6 的 `save_pay_item`；第 2 轮修订，存储与服务分册第八节 C20 请求定归属）。放在 `model.rs` 而不是 `pay_model.rs`，是为了路径就是 `codes::pay_item::CUSTOM_PREFIX`、和一期 `codes::dict` 的写法一样；两个文件都归 WP1。

### 3.3 hr-domain 各计算模块的公开函数签名

下面列的是**必须存在、名字和语义不能变**的公开函数。各模块的私有辅助函数由领域分册定。`Date` 是 `jiff::civil::Date`，`Decimal` 是 `rust_decimal::Decimal`，`YearMonth` 是 `hr_domain::dates::YearMonth`。

```rust
// ---------- money.rs：在现有文件里新增两个函数 ----------
/// 十进制的"分"取整成整数"分"：四舍五入，五也进位（远离零）。每个公式只在最后一步调用一次。
pub fn decimal_to_cents(value: Decimal) -> Result<i64, MoneyError>;
/// 整数"分"取整到某个单位的整数倍：unit_cents = 100 是到元，1000 是到十元。
pub fn round_to_multiple(cents: i64, unit_cents: i64, method: RoundMethod) -> i64;
```

```rust
// ---------- pay_rule.rs：带生效日期的参数 ----------
pub enum RuleScope { PayMonth, TaxPeriod }        // 按工资月份取值 / 按税款所属期取值
pub enum RuleKind { Ratio, Number, Amount, Choice(&'static [(&'static str, &'static str)]), Rounding, Structured }
pub struct RuleSpec {
    pub key: &'static str, pub label: &'static str, pub default: &'static str,
    pub kind: RuleKind, pub scope: RuleScope, pub description: &'static str,
}
pub const RULES: &[RuleSpec];                     // 清单见 3.5
pub fn spec(key: &str) -> Option<&'static RuleSpec>;
pub fn default_value(key: &str) -> Option<&'static str>;      // "按现行……填入"用的参考值
pub fn validate_rule(key: &str, value: &str) -> Result<(), DomainError>;
/// 生效月份不晚于 month 的最新一条未作废记录。month 的种类由 spec(key).scope 决定，调用方负责换算。
pub fn effective<'a>(rules: &'a [PayRule], key: &str, month: YearMonth) -> Option<&'a PayRule>;
pub struct UnionRule { pub ratio: Decimal, pub base: UnionBase, pub round_base: Rounding, pub round_fee: Rounding }
pub enum UnionBase { AfterTax, Gross }            // 基数：税后工资 T / 应发工资 J
pub struct ProrationRule { pub basis: ProrationBasis, pub month_paid_days: Decimal }
pub enum ProrationBasis { PaidDays, CalendarDays }  // 在职计薪天数 ÷ 月计薪天数 / 在职日历天数 ÷ 当月日历天数
pub struct PayRuleSet {                           // 算一个月要用的全部参数，已按各自的归期取好
    pub fixed_ratio: Decimal, pub performance_ratio: Decimal, pub advance_ratio: Decimal,
    pub union_fee: UnionRule, pub proration: ProrationRule, pub holidays: Vec<Date>, pub tax: TaxParams,
    pub close_change_ratio: Decimal,             // 封账确认框里"变化大"的阈值（修订版新增）；只给 close_check 用，calculate 不读它。
                                                  // 没有任何版本时是参考值 0.10（见 resolve 的说明，第 2 轮修订）
}
/// 按工资月份和税款所属期把 RULES 里"计算要用"的键一次取齐；缺哪一项就报错说明去哪里填。
/// 不按"缺了就报错"处理的有三个（第 3 轮把第三个也写明，和领域分册 2.3 的四个分支对齐）：
/// - pay.holidays 没有任何版本时当成空清单（修订版，领域分册 5.2 第 13 条）——使用者没有节假日可录时也要能算工资。
/// - pay.close_change_ratio 没有任何版本时取参考值（default_value，现值 0.10；第 2 轮修订，评审意见 3）——它只影响封账确认框的标黄，
///   正式库的使用者没点"填入"之前也必须能算工资、能封账。close_check 用的阈值就取自同一个月 resolve 的结果，不另取。
/// - pay.month_paid_days 只在折算方式是 paid_days（pay.proration_basis）时才要有；按日历天数折算时可以没有（3.5 的说明"只在 paid_days 下用到"）。
///   这一条不是新增的例外，是原来就有的条件，写在这里免得读成"其余的键一律必填"。
pub fn resolve(rules: &[PayRule], month: PayMonth, tax_period: TaxPeriod) -> Result<PayRuleSet, DomainError>;
pub struct PaydayRule { pub day: u8, pub lag_months: u8 }   // 几号发（31 表示月末）；0 当月发当月，1 次月发上月
pub fn resolve_payday(rules: &[PayRule], month: PayMonth) -> Result<Option<PaydayRule>, DomainError>;  // 没设置返回 None
/// 新建月份时带出计划发放日期；rule 为 None 时返回 None（界面上让使用者直接填日期）。
pub fn default_pay_date(rule: Option<&PaydayRule>, month: PayMonth) -> Option<Date>;
pub fn parse_ratio(text: &str) -> Result<Decimal, DomainError>;
pub fn parse_rounding(text: &str) -> Result<Rounding, DomainError>;
// 修订版：预扣率表的三个类型定义在这里（WP3 就能用），tax.rs 里 pub use 转出——领域分册 5.2 第 3 条。
pub struct WithholdingBracket { pub up_to_cents: Option<i64>, pub rate: Decimal, pub quick_deduction_cents: i64 }
pub struct WithholdingTable { pub brackets: Vec<WithholdingBracket> }       // 按上限从小到大；最后一级上限为 None
pub struct TaxParams { pub basic_deduction_cents: i64, pub table: WithholdingTable }
// 修订版新增：结构化参数"值文本 ↔ 行"的编解码。界面上的结构化编辑器和历史版本对话框只能用它们，不自己拼 JSON
// （金额要写成十进制文本，拼错就是红线 6 的事）——界面分册 8.1 第 3 条。
pub struct DeductionStandard { pub kind: String, pub monthly_cents: Option<i64>, pub note: String }
pub fn parse_withholding_table(value: &str) -> Result<WithholdingTable, DomainError>;
pub fn format_withholding_table(table: &WithholdingTable) -> String;
pub fn parse_deduction_standards(value: &str) -> Result<Vec<DeductionStandard>, DomainError>;
pub fn format_deduction_standards(standards: &[DeductionStandard]) -> String;
pub fn parse_holidays(value: &str) -> Result<Vec<Date>, DomainError>;
pub fn format_holidays(days: &[Date]) -> String;
/// 和 resolve 取的是同一批版本，返回"键 → 生效月份和值"，写 pay_period.rule_versions_json 用（领域分册 1.3）。
/// 缺省取参考值、或按条件可缺的那几个键（没有任何版本时）不在返回的表里。
pub fn resolved_versions(rules: &[PayRule], month: PayMonth, tax_period: TaxPeriod) -> Result<BTreeMap<String, (YearMonth, String)>, DomainError>;
```

```rust
// ---------- payroll.rs：单人的公式 ----------
/// 同一个人各段不重叠、金额不为负、截止月份不早于生效月份。
pub fn check_segments(segments: &[SalaryStandard]) -> Result<(), DomainError>;
/// 某个月生效的那一段（生效月份 ≤ month ≤ 截止月份）；没有返回 None；有两段重叠返回错误。
pub fn standard_for<'a>(segments: &'a [SalaryStandard], method: PayMethod, month: PayMonth)
    -> Result<Option<&'a SalaryStandard>, DomainError>;
/// 从 from 到 to（两头都算）之间的在职计薪天数：周一到周五，加上节假日清单里的日子（二期方案 5.3 的定义）。
pub fn paid_days(from: Date, to: Date, holidays: &[Date]) -> u32;
pub struct DayCount { pub factor_days: u32, pub basis_days: Decimal }   // 分子（在职天数）和分母
/// 不足整月的折算系数：整月返回 None（系数为 1）；from、to 是这个月里在职的起止日（含）。
pub fn proration(employed_from: Date, employed_to: Date, rule: &ProrationRule, holidays: &[Date])
    -> Result<Option<DayCount>, DomainError>;
/// 年度薪酬 × 比例 ÷ 12（× 折算系数），只在最后取整一次。固定工资、预发绩效都用它。
pub fn apply_ratio(annual_cents: i64, ratio: Decimal, days: Option<&DayCount>) -> Result<i64, DomainError>;
/// 固定月金额（× 折算系数）。
pub fn monthly_amount(monthly_cents: i64, days: Option<&DayCount>) -> Result<i64, DomainError>;
/// 工会经费：基数先按 round_base 取整，乘比例，再按 round_fee 取整（二期方案 5.3）。
pub fn union_fee(base_cents: i64, rule: &UnionRule) -> Result<i64, DomainError>;
/// 按项目的取整方式取整一个手工录入的数。
pub fn round_item(cents: i64, rounding: Rounding) -> i64;
```

```rust
// ---------- tax.rs：个税累计预扣 ----------
pub use super::pay_rule::{TaxParams, WithholdingBracket, WithholdingTable};   // 定义在 pay_rule.rs（修订版），这里转出
/// 本纳税年度"本期之前"的累计数：不含同一税款所属期里前几笔的收入、扣除、税额（那三项走 sibling 和 already_withheld_cents）。
/// months_employed 含本期里前几笔已经认领的月份——服务层把它数进来，领域层看到 claims_month = false 就不再加一个月（修订版改正了注释，
/// 原来写"截至上一期（不含本期）"，照它传第二笔的减除费用会少一个月）。
/// tax_paid_cents 是实际扣缴的数：已按扣缴端改过的 R 按改过的数算，扣掉了税款差额（3.1.7）。
/// extra_deduction_cents 里来自扣除记录的部分按扣除记录现行的起止月份算"应扣"，不取已封账月份当时记的数（WP9 的验收）；
/// 手工填的"其他扣除"项（企业年金之类）仍取各份快照里的数。
pub struct TaxHistory {
    pub income_cents: i64, pub special_deduction_cents: i64, pub extra_deduction_cents: i64,
    pub tax_paid_cents: i64, pub months_employed: u32,
}
/// 本税款所属期各笔工资合计的三项。
pub struct TaxPeriodAmounts { pub income_cents: i64, pub special_deduction_cents: i64, pub extra_deduction_cents: i64 }
/// 累计预扣预缴应纳税所得额 × 预扣率 − 速算扣除数（国税总局公告 2018 年第 61 号第六条）；结果为负按 0。
pub fn tax_on_cumulative(taxable_cents: i64, table: &WithholdingTable) -> Result<i64, DomainError>;
pub struct TaxResult {
    pub taxable_cents: i64,          // 累计预扣预缴应纳税所得额
    pub period_tax_cents: i64,       // 这一期各笔合在一起的应预扣预缴税额
    pub this_tax_cents: i64,         // 本笔 = period_tax_cents − already_withheld_cents
    pub cumulative: TaxHistory,      // 本期之后的累计，核对时显示用
}
/// 算一笔工资的个税。
/// - current：本税款所属期各笔的合计（应发 + 并入当月的调整、税前扣除的三险一金、当月的专项附加扣除和其他扣除）。
/// - already_withheld_cents：这一期里别的工资月份已经计提（已封账）的税额。
/// - claims_month：本笔是否认领"这一期的减除费用和任职月份"——同一期的第一笔为 true，后面的为 false。
pub fn tax_for_period(history: &TaxHistory, current: &TaxPeriodAmounts, already_withheld_cents: i64,
                      claims_month: bool, params: &TaxParams) -> Result<TaxResult, DomainError>;
pub struct TaxPeriodGroup { pub tax_period: TaxPeriod, pub months: Vec<PayMonth> }
/// 落在同一个税款所属期的工资月份（按税款所属期归并，月份从小到大）；只返回有两个及以上的组。
pub fn shared_tax_periods(periods: &[(PayMonth, TaxPeriod)]) -> Vec<TaxPeriodGroup>;
```

```rust
// ---------- payroll_run.rs：整月计算 ----------
/// 算一个工资月份需要的全部输入（不碰数据库；快照存的就是它）。所有字段都 Serialize / Deserialize。
pub struct PeriodInput {
    pub month: PayMonth,
    pub tax_period: TaxPeriod,
    pub items: Vec<PayItem>,          // 当时的工资项目和属性
    pub rules: Vec<PayRule>,          // 当时用到的每一个参数的版本
    pub employees: Vec<EmployeePayInput>,
}
pub struct EmployeePayInput {
    pub employee_id: EmployeeId,
    pub employee_no: String,          // 冻结显示用的文字
    pub name: String,
    pub department_name: String,
    pub member_id: Option<PayMemberId>,          // 编辑中的月份有；复算时从快照读
    pub pay_method: PayMethod,
    pub included: bool,
    pub standard: Option<StandardRef>,           // 取的是哪一段：编号、生效月份、金额
    pub employed: Option<(Date, Date)>,          // 这个月里在职的起止日；整月为 None
    pub manual: Vec<(String, Option<i64>)>,      // 手工项：项目编码 → 录入的数（没填为 None）
    pub texts: Vec<(String, String)>,            // 文字项：项目编码 → 内容
    pub adjustments: Vec<AdjustmentInput>,       // 本月落到这个人名下的一次性发放和补差
    pub overrides: Vec<(String, i64)>,           // 被手工改过的计算项：项目编码 → 生效的数（第 1 步只有 R；修订版新增，服务分册 0.2 第 1 条）
    pub tax: EmployeeTaxContext,
}
pub struct StandardRef { pub id: i64, pub effective_from: YearMonth, pub amount_cents: i64 }
pub struct AdjustmentInput {
    pub id: i64, pub kind: AdjustmentKind, pub amount_cents: i64, pub tax_method: TaxMethod,
    pub category: Option<NoTaxCategory>, pub in_gross: bool, pub in_union_base: bool,   // kind、category、in_union_base 是修订版加的
}
pub struct EmployeeTaxContext {
    /// 不计发的人（included = false）由服务层整个装配成零：history 全零、sibling = None、already_withheld_cents = 0、claims_month = true、
    /// extra_deduction_cents = 0，只有 agent_tax_cents 照名单行。calculate 第 1 步本来就跳过他们；写零是为了快照里不留下"好像认领过扣除"的数
    /// （第 2 轮修订，存储与服务分册 3.3 第 9 步）。
    pub history: TaxHistory,                     // 期初累计数 + 本期之前各已封账月份的合计；装配规则见 TaxHistory 的注释和 WP9 的验收
    pub sibling: Option<TaxPeriodAmounts>,       // 同一税款所属期里别的工资月份（已计提）的合计
    pub already_withheld_cents: i64,
    pub claims_month: bool,
    /// 本笔认领的专项附加扣除和其他扣除的月合计。同一期只认领一次：同期前几笔里**计发**的那些笔已经认领的由本笔扣掉，
    /// 前几笔少认领的（封账之后才登记、起始月落在这一期的扣除记录）由本笔补上；不计发的笔按 0 计，不算"认领过"（第 2 轮修订，服务分册 3.4 第 6 步）
    pub extra_deduction_cents: i64,
    pub agent_tax_cents: Option<i64>,            // 封账前录入的扣缴端税额
}
pub struct PayLineResult {
    pub employee_id: EmployeeId,
    pub included: bool,
    pub amounts: BTreeMap<String, i64>,          // 项目编码 → 金额
    pub texts: BTreeMap<String, String>,
    pub overrides: Vec<String>,                  // 被手工改过的计算项的编码
    pub net_cents: Option<i64>,                  // 实发工资；这个人有错、算不出来时为 None
}
pub struct PayProblem { pub employee_id: EmployeeId, pub error: DomainError }
pub struct PeriodOutput {
    pub lines: Vec<PayLineResult>,               // 和输入里的 employees 一一对应、顺序相同
    pub problems: Vec<PayProblem>,               // 算不出来的人（有错的行金额为空，不影响别人）
    pub totals: BTreeMap<String, i64>,           // 合计行：只加"计发"的人
}
/// 整月计算。同一段输入永远得到同一个结果。
pub fn calculate(input: &PeriodInput) -> Result<PeriodOutput, DomainError>;
/// 一笔工资进个税的三项里"不含本笔认领的扣除额"的那部分：收入、专项扣除、来自工资项目的"其他扣除"（下面第 7 步的"本笔的三项"）。
/// calculate 第 7 步用它，服务层从已封账月份的快照取回一笔的数（装配 history、sibling 时）也用它——同一个定义只写这一处，
/// 改了才不会一处改一处漏（第 2 轮修订，领域分册 1.3 / 5.2 第 16 条、存储与服务分册 3.4 的请求）。
/// items 是这一笔用的工资项目和属性，adjustments 是这个人名下的调整记录，amounts 是取整之后的各项金额（第 6 步之后的，或快照里存的那份）。
/// **只看启用的项目，公式、薪酬标准、手工三种来源一视同仁**——计税只看项目的"计入应发"和"计税属性"两个属性，不看来源（第 3 轮修订，评审意见 1）：
/// 公式发放项（固定工资、预发绩效、固定发放额）的"计入应发"也能关掉（3.1.1 的 builtin 一行），关掉后它不进 J、照进实发（第 10 步），
/// 计税收入只能靠这里按属性补上；限定"只看手工项"的话这一项就漏税了。小计项、文字项不算；amounts 里没有的编码按 0（停用的项目不进 amounts）；
/// 不计发的人、算不出来的人三项都是 0。这里的 extra_deduction_cents 只有带"其他扣除"属性的扣款项，不含认领的扣除额，本笔认领的扣除额由调用方另外加。
/// 整数分相加，溢出 → DomainError::general。
pub fn tax_amounts(items: &[PayItem], adjustments: &[AdjustmentInput], amounts: &BTreeMap<String, i64>) -> Result<TaxPeriodAmounts, DomainError>;
```

**整月的检查**（数据本身坏了，`calculate` 返回 `Err`；修订版按领域分册的清单写全）：`items` 里编码重复；十个公式槽各恰好有一个**启用**的项目；`employees` 里同一个人出现两次；`resolve` 缺参数或参数值不对。其余的问题都只算一个人的（`problems`），不影响别人。输入和快照里的 `items` 含停用的项目，计算只用启用的。

`calculate` 对每一个人按下面的顺序算（二期方案 5.3 的那条线；后者只用得到前面的结果）：

1. 不计发的人：金额为空，跳过。
2. 薪酬标准：`standard` 是 `None` → 这个人记一条错（"没有现行有效的薪酬标准"）。年薪制的人 `annual_salary` = 取到的那一段的金额（E 列）。
3. 固定工资、预发绩效（年薪制）或固定发放额（固定月金额）：`apply_ratio` / `monthly_amount`，不足整月的乘折算系数。
4. 手工项：先看符号（发放项不能为负，扣款项也不能为负——默认口径问题 4），再按项目的取整方式取整后参与计算。
5. 应发工资 J = 所有"计入应发"的发放项之和 − 所有"计入应发"的扣款项之和 + 勾了"计入应发"的一次性发放和补差（带符号）。
6. 代扣代缴社保公积金合计 Q = 所有"计入社保合计"的扣款项之和。
7. 个税 R = `tax_for_period`。先看名下的调整记录，逐条防呆（保存时服务层已经拦过，3.6；这里防的是坏快照和坏数据，`field` 都是 `adjustment`。第 2 轮修订，领域分册 2.10 第 7 步）：① `tax_method = separate`（问题 2，"单独计税"第 1 步还没有做）；② `kind = tax_difference` 而计税方式不是"不计税"，或者勾了"计入应发""计入工会经费基数"（税款差额只进实发）；③ 别的不计税记录勾了这两项；④ `tax_method = none` 而没有名目——有一样，这个人记一条错。传给它的"本笔的三项"由 `payroll_run::tax_amounts(&input.items, &这个人的 adjustments, &amounts)` 算（第 2 轮修订：这一个定义同时给服务层从快照取数用）。三项的定义（**所有启用的项目一视同仁，不看是公式、薪酬标准还是手工来的**——计税只看"计入应发"和"计税属性"两个属性；第 3 轮修订，评审意见 1）：收入 = J + **不计入应发**而计税属性是"计入应税收入"的发放项（任何来源都算：公式发放项的"计入应发"也能关掉〔3.1.1 的 `builtin` 一行〕，关掉后它不进 J、照进实发〔第 10 步〕，不在这里补上就漏税）+ **不计入应发**的"并入当月"调整净额（计入应发的已经在 J 里，不再加，否则重复计税——修订版）；专项扣除 = 带"税前扣除的三险一金"属性的扣款项之和；其他扣除（来自项目的部分）= 带"其他扣除"属性的扣款项之和。三项各自再加上同一税款所属期里别的工资月份的同类数（`sibling`），其他扣除再加上本笔认领的扣除额（`tax.extra_deduction_cents`）。然后看 `overrides`：里面有 `income_tax` 时 R 采用那个数，系统数照算只是不采用（修订版新增）——被按扣缴端的数改过的 R 就这样进 S、T、U、V 和合计，封账写的快照一复算才对得上。
8. 扣款合计 S = Q + R；税后工资 T = J − S。
9. 工会经费 U：基数 = 按参数取 T 或 J，再加上勾了"计入工会经费基数"而还没包含在里面的手工项和调整（不计入应发的发放项加，同类的扣款项减；修订版给 `AdjustmentInput` 补了 `in_union_base`，勾了才管用），`union_fee`。基数为负时原先照公式算（补充口径 B）；**2026-12-26 使用者答复"负数时按 0"，基数不大于 0 时经费是 0**。
10. 实发工资 V = T − U + 不计入应发的发放项 − 不计入应发、也不在 S 里的扣款项 + **不计入应发**的一次性发放和补差（带符号，三种计税方式都一样；税款差额也在这一步进实发；计入应发的已经在 J 里，不再加）。
11. 实发小于 0：金额照算。`calculate` 不另出提醒——服务层按 `net_cents < 0` 生成页面的提醒（文字用领域层的 `NEGATIVE_NET_HINT`），所以 `PeriodOutput` 没有 `warnings` 字段（修订版定）。

```rust
// ---------- snapshot.rs：快照与复算 ----------
pub const SNAPSHOT_FORMAT: u32 = 1;
/// 一个人的快照：格式版本号 + 只含这一个人的 PeriodInput。自包含，复算不查库。日期和年月写成文本（2.6）。
#[derive(Serialize, Deserialize)]
pub struct SnapshotDoc { pub format: u32, pub input: PeriodInput }
pub fn encode(doc: &SnapshotDoc) -> Result<String, DomainError>;
pub fn decode(json: &str) -> Result<SnapshotDoc, DomainError>;
pub struct ReplayDifference { pub item_code: String, pub stored_cents: i64, pub replayed_cents: i64 }
pub struct ReplayDiff { pub matched: bool, pub differences: Vec<ReplayDifference> }
/// 把快照里的输入原样再算一遍，和封账时存的金额逐项比。格式版本认不出来时报错，不猜。
pub fn replay(json: &str, stored: &PayLineResult) -> Result<ReplayDiff, DomainError>;
```

### 3.4 预置的工资项目和默认属性

预置清单写在 `hr-app` 的 `seed.rs`（WP4），编码常量写在 `hr-domain` 的 `pay_model.rs`（`codes::pay_item::*`，WP1）。列名取自二期方案 2.2、5.2 的叫法，**和现行表表头是否逐字一致未核实**（1.6 第 1 条）。属性栏里的默认值就是默认口径（问题 3、4、6、7、12）。

| 编码 | 预置列名 | 种类 | 来源 | 公式槽 | 计入应发 | 计入社保合计 | 计税属性 | 取整 | 导出列 |
|---|---|---|---|---|---|---|---|---|---|
| `employee_no` | 工号 | 文字 | 档案 | — | | | | | 不导出 |
| `name` | 姓名 | 文字 | 档案 | — | | | | | B |
| `department` | 部门名称 | 文字 | 档案 | — | | | | | C |
| `id_number` | 身份证号 | 文字 | 档案 | — | | | | | D |
| `annual_salary` | 年度薪酬 | 输入 | 薪酬标准 | — | | | | 到分 | E |
| `fixed_wage` | 固定工资 | 发放项 | 公式 | `fixed_from_annual` | 是 | | | 到分 | F |
| `advance_performance` | 预发绩效 | 发放项 | 公式 | `advance_from_annual` | 是 | | | 到分 | G |
| `fixed_amount` | 固定发放额 | 发放项 | 公式 | `standard_amount` | 是 | | | 到分 | 不导出 |
| `attendance_deduction` | 考勤扣款 | 扣款项 | 手工 | — | 是 | | | 到分 | H |
| `village_allowance` | 驻村补贴 | 发放项 | 手工 | — | 是 | | | 到分 | I |
| `gross_pay` | 应发工资 | 小计 | 公式 | `gross` | | | | | J |
| `social_pension` | 代扣养老 | 扣款项 | 手工 | — | | 是 | 税前扣除的三险一金 | 到分 | K |
| `social_pension_other` | 代扣其他单位养老 | 扣款项 | 手工 | — | | 是 | 与计税无关（问题 6） | 到分 | L |
| `social_unemployment` | 代扣失业 | 扣款项 | 手工 | — | | 是 | 税前扣除的三险一金 | 到分 | M |
| `social_unemployment_other` | 代扣其他单位失业 | 扣款项 | 手工 | — | | 是 | 与计税无关（问题 6） | 到分 | N |
| `social_medical` | 代扣医疗基本险 | 扣款项 | 手工 | — | | 是 | 税前扣除的三险一金 | 到分 | O（和下一项合并成一列；导出表头用 `export_header`，现行表的原文待核实，1.6 第 8 条） |
| `social_critical_illness` | 大病医疗（固定金额） | 扣款项 | 手工 | — | | 是 | 税前扣除的三险一金 | 到分 | O（和上一项合并成一列） |
| `social_hpf` | 代缴公积金 | 扣款项 | 手工 | — | | 是 | 税前扣除的三险一金 | 到元、**四舍五入**（待问题 5）：填 1,234.40 存成 1,234.00，填 1,234.56 存成 1,235.00（修订版写明） | P |
| `social_total` | 代扣代缴社保公积金合计 | 小计 | 公式 | `social_total` | | | | | Q |
| `income_tax` | 代扣个人所得税 | 扣款项 | 公式 | `income_tax` | | | | | R |
| `deduction_total` | 扣款合计 | 小计 | 公式 | `deduction_total` | | | | | S |
| `after_tax` | 税后工资 | 小计 | 公式 | `after_tax` | | | | | T |
| `union_fee` | 代扣工会经费 | 扣款项 | 公式 | `union_fee` | | | 与计税无关 | | U |
| `net_pay` | 实发工资 | 小计 | 公式 | `net_pay` | | | | | V |
| `remark` | 备注 | 文字 | 手工 | — | | | | | W |

说明：

- 序号（现行表的 A 列）不是项目，导出时生成（同一期名册，一期设计方案 6.3 节）。
- 预置的项目全是 `builtin`，`sort_order` 按表里的先后。使用者后来加的项目默认 `builtin = 0`，可以停用。
- `export_header` 预置时都是空的（导出时用项目的名称）；只有 O 列那两个并成一列的项目，拿到现行表表头的脱敏原文后由使用者把排在前的 `social_medical` 的 `export_header` 改成原文（改数据，1.6 第 8 条）。
- 公式槽的含义固定，见 3.3 的 `calculate`。使用者新加的手工项目靠四个属性（计入应发、计入社保合计、计税属性、计入工会经费基数）参与各项合计。
- **三个公式发放项（固定工资、预发绩效、固定发放额）的计税属性在上表里是空的，也就是默认的"与计税无关"（3.1.1 的 `tax_attribute` 默认 `none`），靠"计入应发"进 J、进了 J 就计税。**它们的"计入应发"可以改（上表 `builtin` 那一类的项目只锁编码、种类、来源、公式）：关掉之后这一项不进 J、照进实发，计税只看它的计税属性（3.3 第 7 步，所有来源一视同仁——第 3 轮修订）——所以关"计入应发"时要同时把计税属性改成"计入应税收入"，否则这一项照发不计税。默认属性下碰不到这一条；工资项目维护页对"不计入应发、也不计税"的发放项给一句提示（`ui.md` 2.4.4，8.8 列给它）。
- 六项代扣在第 1 步是手工项；第 2 步把它们的 `source` 改成"按基数和比例算"、给一个公式槽，其余不动。

### 3.5 参数（规则）键清单

登记在 `pay_rule::RULES`。**参考值**只给"填入"按钮用：正式库里由使用者核对后保存（1.5 第 1 条）；演示库由示例数据直接填上。参考值来自二期方案 5.3、5.4，其中政策类数值的现行有效性本次未重新核对（1.6 第 3 条）。

**工资规则**（按**工资月份**取值）

| 键 | 名称 | 种类 | 参考值 | 说明 |
|---|---|---|---|---|
| `pay.fixed_ratio` | 固定工资比例 | 比例 | `0.40` | 固定工资 = 年度薪酬 × 它 ÷ 12 |
| `pay.performance_ratio` | 绩效比例 | 比例 | `0.60` | 预发绩效 = 年度薪酬 × 它 × 预发比例 ÷ 12 |
| `pay.advance_ratio` | 预发比例 | 比例 | `0.30` | |
| `pay.union_ratio` | 工会经费比例 | 比例 | `0.005` | 现行表的做法，待问题 11 书面确认 |
| `pay.union_base` | 工会经费基数取哪一项 | 选择 | `after_tax` | `after_tax` 税后工资 T / `gross` 应发工资 J |
| `pay.union_round_base` | 工会经费基数的取整 | 取整方式 | `ten_yuan:half_up` | 到十元、四舍五入 |
| `pay.union_round_fee` | 工会经费的取整 | 取整方式 | `yuan:half_up` | 到元、四舍五入 |
| `pay.proration_basis` | 不足月按什么折算 | 选择 | `paid_days` | `paid_days` 在职计薪天数 ÷ 月计薪天数 / `calendar_days` 在职日历天数 ÷ 当月日历天数（问题 1） |
| `pay.month_paid_days` | 月计薪天数 | 数值 | `21.75` | 只在 `paid_days` 下用到 |
| `pay.holidays` | 法定节假日 | 结构化（日期清单） | 空 | 值是一份日期清单（使用者录入的全部法定节假日）；和其他参数一样带生效月份，换了一份清单就是新的一版；折算时取落在这个月里的日子。**没有任何版本时当成空清单**，不算缺参数（修订版，领域分册 5.2 第 13 条） |
| `pay.pay_day` | 几号发工资 | 数值（1～31） | 无 | 31 表示月末；问题 22 答复后设置 |
| `pay.pay_month_lag` | 发的是哪个月的工资 | 数值（0 / 1） | 无 | 0 当月发当月，1 次月发上月；问题 22 答复后设置 |
| `pay.close_change_ratio` | 封账对比时"变化大"的阈值 | 比例 | `0.10` | 封账确认框把本月和上个月的各项合计并排显示，某一项的变化超过这个比例的标黄（二期方案第 4 章功能清单，`docs/phase2-plan.md:182`；修订版新增）。**没有任何版本时 `resolve` 取参考值 0.10、不报错**——它只管标黄，不能因为没点"填入"就算不了工资（第 2 轮修订，评审意见 3） |

**个税参数**（按**税款所属期**取值）

| 键 | 名称 | 种类 | 参考值 | 说明 |
|---|---|---|---|---|
| `tax.basic_deduction` | 减除费用标准（每月） | 金额 | `5000.00` | 累计减除费用 = 它 × 任职受雇月份数 |
| `tax.withholding_table` | 预扣率表（工资薪金） | 结构化 | 二期方案 5.4 的七级 | 每一级：上限（最后一级无上限）、预扣率、速算扣除数 |
| `tax.deduction_standards` | 专项附加扣除参考标准 | 结构化 | 二期方案 5.4 的那张表 | 录入扣除时的提示和"按现行政策填入"用，**不是上限**（大病医疗据实扣除、租金分城市） |

校验（`validate_rule`）：比例非负、最多 4 位小数；金额按 `money::parse_cents` 解析；选择项必须在清单里；取整方式必须是 3.3 列出的那几种；`pay.pay_day` 在 1～31 之间；`pay.pay_month_lag` 只能是 0 或 1；`pay.close_change_ratio` 在 0 和 1 之间；预扣率表必须至少一级、上限从小到大、最后一级没有上限、预扣率在 0 和 1 之间。

### 3.6 hr-app 服务层给界面用的用例

都在 `impl HrService` 里，按文件分组。返回 `Result<_, AppError>`。界面用的展示结构放在 `pay/view.rs`，界面按路径 `hr_app::pay::view::…` 引用（不在 `lib.rs` 里再转出一长串名字，免得每加一个类型都要改 `lib.rs`）。

```rust
// ---------- pay/periods.rs：工资月份与名单 ----------
pub fn pay_periods(&self) -> Result<Vec<PayPeriodView>, AppError>;                  // 新的在前
pub fn create_period(&self, month: PayMonth, pay_date: Date, tax_period: Option<TaxPeriod>) -> Result<PayPeriod, AppError>;
    // tax_period 为 None 时按 pay_date 所在月带出。同一个月份只能建一次；只能建在最后一个月份之后（不补建过去的月份）。
pub fn void_period(&self, month: PayMonth, reason: &str) -> Result<(), AppError>;   // 只有编辑中的月份能作废
pub fn refresh_members(&self, month: PayMonth) -> Result<MemberRefresh, AppError>;   // 重新取名单：已关掉的开关保留
pub fn set_included(&self, month: PayMonth, employee: EmployeeId, included: bool, reason: &str, note: &str) -> Result<(), AppError>;
pub fn add_member(&self, month: PayMonth, employee: EmployeeId) -> Result<(), AppError>;
/// 把手工加入的人移出名单：只对 joined_by = manual 的行；置 active = 0，不删除；要原因、记日志（修订版新增，界面分册 8.1 第 20 条）。
pub fn remove_member(&self, month: PayMonth, employee: EmployeeId, reason: &str) -> Result<(), AppError>;
pub fn member_diff(&self, month: PayMonth) -> Result<MemberDiff, AppError>;          // 在职名册和这个月名单的两份差异
/// 新建月份对话框的预填值（修订版新增，界面分册 8.1 第 6 条）：下一个月份、计划发放日期（没设发薪日时为 None）、税款所属期。
pub fn next_period_defaults(&self) -> Result<PeriodDefaults, AppError>;
    // 下一个月份 = 最后一个月份（含已作废的）的下一个月；一个月份都没有时是"今天"所在的月（第 2 轮修订，见下面的规矩）。
pub fn set_negative_note(&self, month: PayMonth, employee: EmployeeId, note: &str) -> Result<(), AppError>;

// ---------- pay/entries.rs：工资表 ----------
pub fn payroll(&self, month: PayMonth) -> Result<PayrollView, AppError>;             // 页面的全部数据
pub fn calculate_payroll(&self, month: PayMonth) -> Result<CalcReport, AppError>;    // "计算"按钮
pub fn preview_entries(&self, month: PayMonth, changes: &[EntryChange]) -> Result<EntryEditPreview, AppError>;  // 只校验不写
pub fn set_entries(&self, month: PayMonth, changes: &[EntryChange], source: EntrySource) -> Result<EntryEditReport, AppError>;   // 写入并自动重算；source 只用来记日志（修订版加的参数，服务分册 0.2 第 2 条）
pub fn clear_override(&self, month: PayMonth, employee: EmployeeId, item_code: &str) -> Result<(), AppError>;   // 恢复系统数

// ---------- pay/standards.rs：薪酬标准 ----------
pub fn salary_standards(&self, employee: Option<EmployeeId>) -> Result<Vec<SalaryStandardRow>, AppError>;   // 带工号、姓名、部门（修订版，界面分册 8.1 第 9 条）
pub fn current_salary_standard(&self, employee: EmployeeId, month: PayMonth) -> Result<Option<SalaryStandard>, AppError>;
pub fn save_salary_standard(&self, standard: &mut SalaryStandard) -> Result<Vec<String>, AppError>;   // 返回追溯提示（可空）
pub fn void_salary_standard(&self, id: SalaryStandardId, reason: &str) -> Result<(), AppError>;

// ---------- pay/tax_data.rs：个税资料 ----------
pub fn tax_deductions(&self, employee: Option<EmployeeId>) -> Result<Vec<TaxDeductionRow>, AppError>;   // 带工号、姓名、部门（修订版）
pub fn save_tax_deduction(&self, record: &mut TaxDeduction) -> Result<Vec<String>, AppError>;        // 返回追溯提示
pub fn void_tax_deduction(&self, id: TaxDeductionId, reason: &str) -> Result<(), AppError>;
pub fn tax_openings(&self, tax_year: i16) -> Result<Vec<TaxOpening>, AppError>;
/// 期初累计数小向导的默认值（修订版新增，服务分册 0.2 第 12 条）：每个没作废的员工一条；任职受雇月份数由服务层按入职日期估，
/// 从 max(本纳税年度 1 月, 最初入职月份) 数到 as_of_month；它只是起点，保存时同样过领域层的 check_opening。
pub fn tax_opening_drafts(&self, tax_year: i16, as_of_month: TaxPeriod) -> Result<Vec<TaxOpeningDraft>, AppError>;
pub fn save_tax_openings(&self, tax_year: i16, rows: Vec<TaxOpening>) -> Result<TaxOpeningReport, AppError>;   // 一次保存一年；清单里没有的人不动；返回写入几人和提醒（修订版改了返回类型）
    // 每一行都过领域层的 tax::check_opening：Err 是不能保存的错误（整批不写），Ok(Some) 是提醒、跟着返回值带给界面显示。
    // check_opening 用的个税参数按税款所属期 = as_of_month 那一期取（期初数是截至那一期的累计）——只取 tax.basic_deduction、tax.withholding_table 两个键，
    // 不走要取齐全部参数的 resolve。那一期取不到这两个键（没有版本或解析不出来）时，改用 pay_rule::default_value 的参考值拼 TaxParams 照样调它：
    // 三条 Err（年度不一致、月份数超、累计为负）照拦，录入不被参数拦住；"比按累计收入算出来的还多"那条提醒按参考值算，文字后面注明"按参考的个税参数算的"
    // （第 3 轮修订，存储与服务分册 4.4 第 3 条。原来写的"参数没设置时跳过那条提醒"和领域分册的"参数没设置时服务层不调它"对不上——
    // check_opening 的签名要 &TaxParams，三条 Err 和那条提醒在同一个函数里，不调它就等于放过了负数、错年度的期初数）。
    // 期初累计数的文件导入第 1 步不做（1.2），source 只会是 typed。
    // 被拒时 AppError::Issues 每一条的 field 是那个人的工号（和 save_adjustments 一样），文字前面带"某（工号）："——界面据此选中那个人（第 2 轮修订，界面分册 8.1 第 28 条）。

// ---------- pay/rules.rs：工资规则与工资项目 ----------
pub fn pay_rules(&self) -> Result<Vec<PayRuleView>, AppError>;                       // 每个键的全部版本 + 参考值
pub fn save_pay_rule(&self, key: &str, effective_from: YearMonth, value: &str, note: &str) -> Result<(), AppError>;
pub fn void_pay_rule(&self, id: PayRuleId, reason: &str) -> Result<(), AppError>;
pub fn pay_items(&self) -> Result<Vec<PayItem>, AppError>;
pub fn save_pay_item(&self, item: &mut PayItem) -> Result<bool, AppError>;           // 返回是不是新增；code 为空时由服务层起一个（修订版，界面分册 8.1 第 21 条）
    // 起法（第 2 轮修订，存储与服务分册 4.5）：codes::pay_item::CUSTOM_PREFIX（"custom_"）加三位流水号——custom_001、custom_002……
    // 取库里已有编码里这种样子的最大号加一，没有就从 001 起；停用的项目也占号。起好回填到 item.code。

// ---------- pay/adjustments.rs：一次性发放与补差 ----------
pub fn adjustments(&self, month: PayMonth) -> Result<Vec<AdjustmentRow>, AppError>;      // 带工号、姓名（修订版）
pub fn save_adjustment(&self, adjustment: &mut PayAdjustment) -> Result<(), AppError>;
/// 一次给多个人登记同样的一笔（修订版新增，界面分册 8.1 第 25 条）：一个事务里按 save_adjustment 同样的顺序逐人校验，
/// 有任何一人不过就整批不写（AppError::Issues 的 field 放那个人的工号，界面好标出来），全过才写入、只重算一次、记一条日志。返回登记了几人。
pub fn save_adjustments(&self, month: PayMonth, template: &AdjustmentTemplate, employees: &[EmployeeId]) -> Result<usize, AppError>;
pub fn void_adjustment(&self, id: PayAdjustmentId, reason: &str) -> Result<(), AppError>;

// ---------- pay/tax_check.rs：和扣缴端核对税额 ----------
pub fn tax_check(&self, month: PayMonth) -> Result<TaxCheckView, AppError>;
pub fn set_agent_tax(&self, month: PayMonth, figures: &[(EmployeeId, i64)], source: AgentTaxSource) -> Result<usize, AppError>;
pub fn apply_agent_tax(&self, month: PayMonth, employees: &[EmployeeId]) -> Result<usize, AppError>;  // 按扣缴端的数改 R

// ---------- pay/closing.rs：封账、发放日期、复算 ----------
pub fn close_check(&self, month: PayMonth) -> Result<CloseCheck, AppError>;
pub fn close_period(&self, month: PayMonth, pay_date: Date, note: &str) -> Result<CloseReport, AppError>;
pub fn correct_pay_date(&self, month: PayMonth, actual: Date) -> Result<PayDateCorrection, AppError>;
pub fn replay_period(&self, month: PayMonth) -> Result<ReplayReport, AppError>;

// ---------- pay/standards_import.rs、pay/tax_import.rs、pay/sheet_import.rs：批量导入 ----------
pub fn preview_standards_import(&self, path: &Path) -> Result<SimpleImportPreview, AppError>;
pub fn apply_standards_import(&self, path: &Path) -> Result<SimpleImportResult, AppError>;
pub fn preview_deduction_import(&self, path: &Path) -> Result<SimpleImportPreview, AppError>;
pub fn apply_deduction_import(&self, path: &Path) -> Result<SimpleImportResult, AppError>;
pub fn preview_agent_tax_import(&self, month: PayMonth, path: &Path) -> Result<AgentTaxImportPreview, AppError>;
pub fn apply_agent_tax_import(&self, month: PayMonth, path: &Path) -> Result<usize, AppError>;
pub fn preview_sheet_import(&self, month: PayMonth, path: &Path) -> Result<EntryEditPreview, AppError>;   // 预览里的 changes 原样交给 set_entries(.., EntrySource::Imported)
// 修订版新增（界面分册 8.1 第 24 条）：写工作簿的公开函数（不在 impl HrService 里），给界面测试当夹具，同一期 hr_app::sample::write_roster_workbook
// （crates/hr-app/src/sample.rs:1684）的做法；行的类型由服务分册定，数据由调用方给（测试里全是编造的）。
pub fn write_standards_workbook(path: &Path, rows: &[StandardsImportRow]) -> Result<(), AppError>;       // 在 pay/standards_import.rs
pub fn write_agent_tax_workbook(path: &Path, rows: &[AgentTaxImportRow]) -> Result<(), AppError>;        // 在 pay/tax_import.rs：工号、姓名、本期税额

// ---------- pay/export.rs、pay/slips.rs：导出 ----------
pub fn export_payroll(&self, month: PayMonth, path: impl AsRef<Path>, reveal_sensitive: bool) -> Result<PayrollExport, AppError>;
pub fn export_pay_slips(&self, month: PayMonth, path: impl AsRef<Path>) -> Result<usize, AppError>;
/// "另存为"对话框要的建议文件名（不含扩展名；修订版新增，界面分册 8.1 第 22 条、交付分册 1.6）。规则第 1 步写在代码里，不新增参数。
pub fn export_file_names(&self, month: PayMonth) -> Result<ExportFileNames, AppError>;
```

**每个用例的规矩**（服务分册细化，但下面各条不能少）：

- **封账拦截**：凡是针对某个工资月份的写用例——`refresh_members`、`set_included`、`add_member`、`remove_member`、`set_negative_note`、`set_entries`、`clear_override`、`save_adjustment`、`save_adjustments`、`void_adjustment`、`set_agent_tax`、`apply_agent_tax`、`apply_agent_tax_import`——在事务里第一件事调 `ensure_editable`。例外只有三个：`void_period`（只对编辑中的月份）、`close_period`（只对编辑中的月份，封账自己把状态改掉）、`correct_pay_date`（只对已封账的月份）。薪酬标准、扣除记录、期初累计数、规则、工资项目的写用例不针对月份，不调它。
- 取名单的规则（二期方案 6.3）：这个月里至少有一天处于"工资口径不是'不进'"的状态的人进名单；名单口径取这个人现行薪酬标准的发法，没有薪酬标准时按状态的默认口径；退休、未入职的人不进；当月离职的人进当月这一期。名单在新建时生成并存进 `pay_member`；之后档案有变动不会自动改，要点"重新取名单"（已封账的月份不能重取）。
- `calculate_payroll`：装配 `PeriodInput`（`pay/input.rs`，其中的 `overrides` 取 `pay_entry` 里 `origin = override` 的格——修订版）→ `payroll_run::calculate` → 把结果里来源是**公式或薪酬标准**的项目写进 `pay_entry`（`origin = calculated`；年度薪酬也写，不写导不出 E 列——修订版，服务分册 0.2 第 8 条），`override` 的格保留、只更新它的 `system_cents` → 写 `calculated_at` 和 `rule_versions_json` → 记日志。手工项不动。会改动金额的用例（`set_entries`、`clear_override`、`set_included`、`add_member`、`remove_member`、`refresh_members`、`save_adjustment`、`save_adjustments`、`void_adjustment`、`apply_agent_tax`）都在同一个事务里重算一遍。
- `set_entries`：只接受 `source = manual` 的项目；金额用 `money::parse_cents` 解析；扣款项不能为负（默认口径问题 4）；按项目的取整方式取整并在报告里列出"被取整过的格"；写入（`origin = manual`）后自动重算；返回新的 `PayrollView`。单格编辑、整块粘贴、按模板导入最后都走它，传入的 `source` 只用来记日志（修订版）。
- `close_check`（修订版写全）：用当前的输入**干跑一遍** `calculate`，和存的结果逐项比（不含 `override` 的格），不一致就是"结果不是最新的"。拦住的原因按这个顺序查，每一条都是一条能直接显示的 `DomainError`（`field` 用 `close`）：① 没算过；② 算完又改了输入；③ 有人算不出来（干跑的问题加装配时跳过的人）；**整月算不出来**——`calculate` 直接返回 `Err`（某个必需参数一版都不剩）——也算在这一条里拦住，文字用领域层那句、`field` 仍是 `close`，这时第 ④ 条不查（没有可比的结果），第 ⑤ ⑦ ⑧ 条照查（第 3 轮修订，存储与服务分册 4.8 第 3 条）；④ 税额核对里差额不为 0 的行；⑤ 本月是它的税款所属期里**最后一笔**时，计发的人里没录扣缴端税额的有 N 人——文字写明"确实拿不到的，封账时在说明里写原因"，`close_period` 的说明非空时这一条不算拦住（本月后面还有同期的月份时不查）；⑥ 实发为负又没填说明的行；⑦ 同一税款所属期里工资月份在前的月份还没封账（补充口径 D）；⑧ 本纳税年度里税款所属期在前的月份还在编辑中（补充口径 D）。另外给确认框汇总：本月的人数（名单几人、计发几人）和各项合计、上个月的同一组数、每一项的变化和"变化大"的标记（`CloseCheck`，阈值 `pay.close_change_ratio`——取自同一个月 `resolve` 的结果，没有版本时是参考值 0.10）。"上个月"是工资月份正好是本月上一个月的那个月份，存在而且没作废才有，否则没有对比；**它还在编辑中时照样给**（数是它现在存的格；封账的先后由第 ⑧ 条管），`MonthTotals.status` 让界面写一句"上个月还没封账，数字还会变"。`change_ratio` 写成百分数的文字、保留一位小数（例如 `12.3%`），**标不标黄拿这个取整之后的数和阈值比**（显示 `10.0%` 就标黄；比例全用 `Decimal` 算——第 3 轮修订，存储与服务分册第八节 C25）。判"变化大"用的阈值另放进 `CloseCheck.change_threshold`（和 `change_ratio` 同一个格式，如 `10.0%`），界面写说明文字时直接用它，不自己从 `pay_rules()` 里再推一遍（界面分册 5.6 现在是自己推的——同一个取值规则写两处，以后改一处漏一处；第 3 轮修订，界面分册修订说明 (2) 提的可选做法）；`calculate` 整个返回 `Err`、取不到阈值时它是 `None`，界面不写那句，`changes` 照列、`notable` 全是 false。⑦ ⑧ 两条涉及的月份另放进 `CloseCheck.must_close_first`（每个月份一条拦住的原因；月份从小到大、去重），界面要做"去封 ×× 月"的按钮时用（界面分册已经做了）。以上是第 2、3 轮修订（存储与服务分册 4.8 第 10 条、第八节 C23、C25；界面分册 8.1 第 29 条、修订说明 (2)）。
- `close_period`：先做和 `close_check` 同一段代码的检查（说明非空时去掉第 ⑤ 条），有拦住的原因就返回 `AppError::Issues`；否则在一个事务里按"重写一遍结果 → 写快照（一人一行，含"不计发"的人）→ 把状态改成 `closed`"的顺序做，同时把 `planned_pay_date` 写成传入的 `pay_date`（修订版），记 `closed_at` / `closed_by` / `close_note`、记日志。封账前的检查和封账本身用同一段代码，免得查的和写的不是一回事。
- `apply_agent_tax`：对指定的人把 R 的 `amount_cents` 改成扣缴端的数（`system_cents` 留着系统数，`origin = override`）。同一税款所属期有几份工资表时改的是**后一笔**，值 = 扣缴端的数 − 别的月份已计提的 R 之和（二期方案 7.3）。
- `correct_pay_date`：只对已封账的月份；写 `actual_pay_date`，按新日期重算 `tax_period`，往每一行的 `appendix_json` 追加一条，记日志；税款所属期变了时返回提示（归期变了会影响个税的累计，差额按下月退还或补收处理，二期方案 5.6）。**不重算、不改任何金额。**
- 追溯提示：`save_salary_standard`、`save_tax_deduction` 保存后检查新的日期段是否落在已封账的月份里，是就返回二期方案 5.6 的那两句话，不拦。
- `save_adjustment`、`save_adjustments`（修订版写全；第 2 轮把"一律写 0"那句改明白，评审意见 2）：员工必须在本月的名单里、在本月计发；补发为正、补扣为负、一次性发放不能为 0；**选"不计税"时名目必填，`in_gross`、`in_union_base` 写 0**（服务层不信任提交上来的两个勾选，一律改成 0；二期方案 5.6"不计税的款项不进应发、不计工会经费"）；**选别的计税方式时名目为空**，`in_gross`、`in_union_base` 按表单填的写；补发、补扣必须关联原月份；原因非空。**税款差额**（`kind = tax_difference`，补充口径 C）：`origin_period_id` 必须是一个已封账的月份，名目和符号要对得上（退还多扣的税款为正、补收少扣的税款为负），计税方式固定"不计税"；**是退还（正数）时，金额不能超过原月份这个人的"存下的 R − 已经登记（没作废）的税款差额"**，超过了拒绝保存，文字说明那个月实际扣了多少、最多还能退多少（补充口径 C，第 2 轮修订；第 3 轮补三个细节：修改一条已有的记录时把它自己排除在外，补收〔负数〕没有上限，上限因为坏数据小于 0 时按 0.00 说——存储与服务分册 4.6 第 6 条）。补扣的金额由**界面取负**之后再交进来（1.5 第 11 条），服务层只认符号。`save_adjustments` 的 `template` 对每个人都一样，有一个人不过就整批不写；`employees` 里**同一个人出现两行直接拒**——上限是按库里已登记的数判的，同一个人的两笔各自都过、合起来会超（第 3 轮修订，存储与服务分册 `save_adjustments`）。
- `save_pay_item`（修订版）：`code` 为空时由服务层起一个——`codes::pay_item::CUSTOM_PREFIX` 加三位流水号，起法写在上面签名处的注释里（第 2 轮修订，存储与服务分册 4.5）；带了编码就原样用。
- `next_period_defaults`（修订版；第 2 轮改了"下一个月份"的读法）：下一个月份是**最后一个月份（含已作废的）的下一个月**——按"最后一个没作废的"算的话，最新月份刚作废时预填的就是那个作废月份，一点保存就被"同一个月份只能建一次"拒绝（`pay_period.month` 唯一，含已作废的）；库里一个月份都没有时预填"今天"所在的月（技术上的默认值，使用者可以改）；计划发放日期按 `pay_rule::default_pay_date`，税款所属期按 `TaxPeriod::of(计划发放日期)` 带出。
- 导出两个用例写完文件后记日志；`export_payroll` 的 `reveal_sensitive` 为真时摘要里写明"含敏感信息的完整值"（同一期名册导出，`crates/hr-app/src/rosters.rs:204-237`）。

**每个用例记什么操作日志**。操作类型和对象种类用 3.8 的新编码或一期已有的编码；摘要一律不写金额（1.5 第 6 条）：

| 用例 | 操作类型 | 对象 | 摘要里写什么 |
|---|---|---|---|
| `create_period` | `register` | `pay_period` | 新建哪个月、计划几号发放、税款所属期、名单几人 |
| `void_period` | `void` | `pay_period` | 作废哪个月；原因 |
| `refresh_members` | `modify` | `pay_period` | 重新取名单：新增几人、移出几人，已关掉的计发开关保留 |
| `set_included` | `modify` | `pay_member` | 哪个月、谁（姓名、工号）本月不计发（原因名称）/ 恢复计发 |
| `add_member` | `register` | `pay_member` | 哪个月、手工加入了谁 |
| `remove_member` | `void` | `pay_member` | 哪个月、把手工加入的谁移出名单；原因（修订版加） |
| `set_negative_note` | `modify` | `pay_member` | 哪个月、谁实发为负的处理说明 |
| `calculate_payroll` | `calculate` | `pay_period` | 计算哪个月：几人，几人有问题 |
| `set_entries` | `modify` | `pay_entry` | 改了哪个月：几人几格（项目名称）、来自单格 / 粘贴 / 导入 |
| `clear_override` | `modify` | `pay_entry` | 哪个月、把谁的哪一项恢复成系统计算的数 |
| `save_salary_standard` | `register` 或 `modify` | `salary_standard` | 谁、自几月起按哪种发法（不写金额） |
| `void_salary_standard` | `void` | `salary_standard` | 谁、自几月起的那一段；原因 |
| `save_tax_deduction` | `register` 或 `modify` | `tax_deduction` | 谁、哪一种扣除、自几月至几月 |
| `void_tax_deduction` | `void` | `tax_deduction` | 同上；原因 |
| `save_tax_openings` | `modify` | `tax_opening` | 保存哪一年的期初累计数：几人（录入；第 1 步没有导入） |
| `save_pay_rule` | `parameter` | `pay_rule` | 设置「参数名称」：自几月起（不写值，同一期改参数的做法，`crates/hr-app/src/system.rs:81-117`） |
| `void_pay_rule` | `void` | `pay_rule` | 作废「参数名称」自几月起的那一版；原因 |
| `save_pay_item` | `dict_maintain` | `pay_item` | 新增 / 修改工资项目「名称」 |
| `save_adjustment` | `adjust` | `pay_adjustment` | 哪个月、给谁登记了一次性发放 / 补发 / 补扣 / 税款差额（计税方式），关联哪个月；原因 |
| `save_adjustments` | `adjust` | `pay_adjustment` | 哪个月、给某某等 N 人登记了同样的一笔（种类、计税方式），关联哪个月；原因（修订版加） |
| `void_adjustment` | `void` | `pay_adjustment` | 同上；原因 |
| `set_agent_tax` | `tax_check` | `pay_period` | 录入哪个月的扣缴端税额：几人；手工录入 / 从哪个文件导入 |
| `apply_agent_tax` | `tax_check` | `pay_entry` | 哪个月、按扣缴端的数修改了几人的代扣个人所得税（姓名） |
| `close_period` | `close_period` | `pay_period` | 封账哪个月：共几人；计划发放日期；封账说明 |
| `correct_pay_date` | `modify` | `pay_period` | 更正哪个月的实际发放日期：从几号到几号，税款所属期从哪期到哪期 |
| `replay_period` | `replay` | `pay_snapshot` | 复算哪个月：几人全部一致 / 几人里有几人不一致 |
| 三个 `apply_*_import` | `import` | 对应的表 | 导入什么：新增几条、修改几条、跳过几条；文件名；先自动备份（`guarded_transaction`） |
| `export_payroll` | `export` | `pay_period` | 导出哪个月的工资表：在岗几人、内退（待岗）几人；含敏感信息的完整值 |
| `export_pay_slips` | `export` | `pay_period` | 导出哪个月的工资条：几人 |

**界面直接用到的几个展示结构**（都在 `pay/view.rs`）：

```rust
pub struct PayPeriodView { pub month: PayMonth, pub planned_pay_date: Date, pub actual_pay_date: Option<Date>, pub tax_period: TaxPeriod,
    pub status: PeriodStatus, pub calculated_at: Option<String>, pub closed_at: String, pub closed_by: String, pub member_count: usize,
    pub void_reason: String, pub voided_at: String, pub voided_by: String }       // 后三项修订版加（界面分册 8.1 第 10 条）
pub struct PeriodDefaults { pub month: PayMonth, pub pay_date: Option<Date>, pub tax_period: Option<TaxPeriod> }   // 修订版加
pub struct EntryChange { pub employee: EmployeeId, pub item_code: String, pub amount_text: Option<String>, pub text: Option<String> }
    // amount_text 是使用者填的原文（如 "1,234.40"），由服务层解析；同一个人同一项目出现多次时后者为准
pub enum EntrySource { Single, Pasted, Imported }         // 改动从哪来；只用来记日志（修订版加）
pub struct PreviewCell { pub employee: EmployeeId, pub employee_no: String, pub name: String, pub item_code: String, pub item_label: String,
    pub old_cents: Option<i64>, pub new_cents: Option<i64>, pub old_text: Option<String>, pub new_text: Option<String>,
    pub rounded: bool, pub problem: Option<String> }
    // 金额项给旧值、新值；文字项（备注）给旧文、新文；rounded 是这一格按项目的取整方式取整过（工号、姓名、项目名称和这几项是修订版加的）
pub struct EntryEditPreview { pub changes: Vec<EntryChange>, pub cells: Vec<PreviewCell>, pub error_cells: usize, pub rounded_cells: usize, pub employees: usize }
    // changes 是校验之后要写的那一份（去重后的）；确认后原样交给 set_entries——按文件导入的不用自己拼回去（修订版加）
pub struct EntryEditReport { pub view: PayrollView, pub written: usize, pub rounded_cells: usize, pub source: EntrySource }
pub struct PayLineView { pub employee_id: EmployeeId, pub employee_no: String, pub name: String, pub department: String,
    pub id_number_masked: String, pub included: bool, pub off_reason: String, pub off_note: String, pub pay_method: PayMethod,
    pub joined_by: JoinSource,
    pub amounts: BTreeMap<String, Option<i64>>, pub system: BTreeMap<String, Option<i64>>, pub texts: BTreeMap<String, String>, pub overrides: Vec<String> }
    // off_reason 是原因的名称（库里存的是字典编码，由服务层翻译）；off_note 是不计发的补充说明（修订版写明、新增，界面分册 8.1 第 26 条）
    // joined_by 是这一行怎么进的名单：rule 按规则带出 / manual 手工加入——"移出名单"只对 manual 的行开放（第 2 轮修订，界面分册 8.1 第 27 条）
pub struct PayrollView { pub period: PayPeriodView, pub items: Vec<PayItem>, pub lines: Vec<PayLineView>, pub totals: BTreeMap<String, i64>,
    pub problems: Vec<PayProblemView>, pub warnings: Vec<PayWarningView>, pub needs_recalc: bool,
    pub shared_tax_periods: Vec<PayMonth>, pub adjustment_net: BTreeMap<EmployeeId, i64> }
pub struct TaxCheckRow { pub employee_id: EmployeeId, pub employee_no: String, pub name: String,
    pub system_cents: Option<i64>, pub stored_cents: Option<i64>, pub agent_cents: Option<i64>, pub diff_cents: Option<i64>, pub overridden: bool }
    // diff = 扣缴端数 − 生效的 R；有扣缴端数且 diff ≠ 0 就是"未处理的差异"
pub struct TaxCheckView { pub month: PayMonth, pub tax_period: TaxPeriod, pub siblings: Vec<PayMonth>, pub rows: Vec<TaxCheckRow>, pub unresolved: usize }
pub struct MonthTotals { pub month: PayMonth, pub status: PeriodStatus, pub member_count: usize, pub included_count: usize, pub totals: BTreeMap<String, i64> }
    // status 是这个月份的状态：previous 还在编辑中时界面要写一句"上个月还没封账，数字还会变"（第 2 轮修订）
pub struct TotalChangeRow { pub item_code: String, pub item_label: String, pub last_cents: Option<i64>, pub this_cents: i64,
    pub change_cents: Option<i64>, pub change_ratio: Option<String>, pub notable: bool }
    // 上个月没有这一项时 last / change / ratio 为 None；ratio 是百分数的文字、保留一位小数（上个月是 0 时也是 None）；
    // notable 是"变化大"（拿取整后的 ratio 和 pay.close_change_ratio 比；上个月为 0 而本月不为 0 也算）
pub struct CloseCheck { pub month: PayMonth, pub blockers: Vec<DomainError>, pub needs_recalc: bool, pub tax_diffs: Vec<TaxCheckRow>,
    pub without_agent_tax: usize, pub negative_rows: Vec<PayWarningView>,
    pub this_month: MonthTotals, pub previous: Option<MonthTotals>, pub changes: Vec<TotalChangeRow>,
    pub must_close_first: Vec<PayMonth>, pub change_threshold: Option<String> }
    // 修订版：人数、合计、上个月的数、变化都在这里（原来只有 member_count、totals 两个粒度不够的字段——界面分册 8.1 第 1 条）
    // must_close_first：第 ⑦ ⑧ 两条涉及的、要先封账的月份（月份从小到大，去重）；没有就是空的（第 2 轮修订，界面分册 8.1 第 29 条）
    // change_threshold：判"变化大"用的阈值，百分数的文字、一位小数（和 change_ratio 同一个格式化函数）；整月算不出来、取不到时是 None（第 3 轮修订）
pub struct ReplayMismatch { pub employee_no: String, pub name: String, pub item_label: String, pub stored_cents: i64, pub replayed_cents: i64 }
pub struct ReplayReport { pub month: PayMonth, pub rows: usize, pub matched: usize, pub mismatches: Vec<ReplayMismatch>, pub notes: Vec<String> }
    // 项目显示名称；notes 放解码失败、格式版本认不出这类整行的原因（修订版加）
```

存储与服务分册草拟、修订版采纳进契约的其余展示结构（字段照它的 3.6，改过的几处标了"修订版"）：

```rust
pub struct PayProblemView { pub employee: EmployeeId, pub employee_no: String, pub name: String, pub message: String }
pub enum WarningKind { NegativeNet, SplitEmployment }     // 实发为负 / 同一月两段在职、按第一段算
pub struct PayWarningView { pub employee: EmployeeId, pub employee_no: String, pub name: String, pub kind: WarningKind, pub message: String,
    pub net_cents: Option<i64>, pub negative_note: String }        // 实发为负时是它的实发；已填的手工处理说明，没填为空
pub struct CalcReport { pub calculated_at: String, pub employees: usize, pub included: usize, pub problems: usize, pub warnings: usize }
pub struct MemberLabel { pub employee: EmployeeId, pub employee_no: String, pub name: String }
pub struct MemberRefresh { pub added: Vec<MemberLabel>, pub removed: Vec<MemberLabel>, pub reactivated: Vec<MemberLabel>,
    pub kept_off: usize, pub deactivated: usize }
pub struct DiffRow { pub employee: EmployeeId, pub employee_no: String, pub name: String, pub status: String, pub explanation: String }
pub struct MemberDiff { pub month: PayMonth, pub in_roster_not_paid: Vec<DiffRow>, pub paid_not_in_roster: Vec<DiffRow>, pub unexplained: Vec<DiffRow> }
pub struct SalaryStandardRow { pub standard: SalaryStandard, pub employee_no: String, pub name: String, pub department: String }     // 修订版加
pub struct TaxDeductionRow { pub record: TaxDeduction, pub employee_no: String, pub name: String, pub department: String }         // 修订版加
pub struct AdjustmentRow { pub record: PayAdjustment, pub employee_no: String, pub name: String }                                 // 修订版加
pub struct AdjustmentTemplate { pub kind: AdjustmentKind, pub amount_cents: i64, pub tax_method: TaxMethod, pub category: Option<NoTaxCategory>,
    pub in_gross: bool, pub in_union_base: bool, pub reason: String, pub origin_period_id: Option<PayPeriodId> }     // save_adjustments 的"一笔的共同内容"，修订版加
pub struct TaxOpeningDraft { pub employee: EmployeeId, pub employee_no: String, pub name: String, pub department: String,
    pub months_employed_default: u32, pub recorded: bool }                                                          // 修订版加
pub struct TaxOpeningWarning { pub employee: EmployeeId, pub employee_no: String, pub name: String, pub message: String }
pub struct TaxOpeningReport { pub written: usize, pub warnings: Vec<TaxOpeningWarning> }                                           // 修订版改
pub struct PayRuleView { pub key: String, pub label: String, pub description: String, pub scope: &'static str,
    pub reference: Option<String>, pub current: Option<PayRule>, pub versions: Vec<PayRule>, pub voided: Vec<PayRule> }
pub struct CloseReport { pub month: PayMonth, pub member_count: usize, pub included_count: usize, pub totals: BTreeMap<String, i64>,
    pub planned_pay_date: Date, pub tax_period: TaxPeriod, pub tax_period_matches_pay_date: bool, pub closed_at: String }
pub struct PayDateCorrection { pub month: PayMonth, pub planned_pay_date: Date, pub previous_actual: Option<Date>, pub actual_pay_date: Date,
    pub tax_period_before: TaxPeriod, pub tax_period_after: TaxPeriod, pub tax_period_changed: bool, pub note: String }
pub struct SimpleImportPreview { pub file_name: String, pub sheet: String, pub rows: usize, pub to_insert: usize, pub to_update: usize,
    pub to_skip: usize, pub problems: Vec<(u32, String)>, pub has_errors: bool }
pub struct SimpleImportResult { pub backup: PathBuf, pub batch_id: i64, pub inserted: usize, pub updated: usize, pub skipped: usize }
pub struct AgentTaxRow { pub row_no: u32, pub employee: EmployeeId, pub employee_no: String, pub name: String, pub agent_cents: i64 }
pub struct AgentTaxImportPreview { pub file_name: String, pub rows: Vec<AgentTaxRow>, pub duplicate_numbers: Vec<(u32, String)>,
    pub name_mismatches: Vec<(u32, String, String)>, pub unmatched: Vec<(u32, String)>, pub bad_amounts: Vec<(u32, String)>, pub has_errors: bool }
pub struct PayrollExport { pub path: PathBuf, pub on_duty: usize, pub monthly: usize, pub reveal_sensitive: bool }
pub struct ExportFileNames { pub payroll: String, pub pay_slips: String }       // 不含扩展名；修订版加
```

### 3.7 工资表页面：哪些列是公式列、哪些能改、数据怎么进出

| 列 | 项目 | 来源 | 页面上 | 导出 |
|---|---|---|---|---|
| 工号 | `employee_no` | 档案 | 只读 | 不导出 |
| 姓名、部门名称 | `name`、`department` | 档案、取名单时算出的月末部门 | 只读 | B、C |
| 身份证号 | `id_number` | 档案 | 只读，只有掩码。第 1 步页面上不提供整表显示完整号码（1.2；修订版改），完整值只在导出时勾选、二次确认、记日志 | D |
| 本月计发 | —（名单上的开关，不是工资项目） | 名单 | 开关；关掉时弹出选原因的小框，整行变灰 | 不计发的人整行不导出 |
| 年度薪酬 | `annual_salary` | 薪酬标准 | 只读；要改去"薪酬标准"页 | E |
| 固定工资、预发绩效、固定发放额 | `fixed_wage`、`advance_performance`、`fixed_amount` | 公式 | 只读（浅灰底） | F、G、不导出 |
| 考勤扣款、驻村补贴 | `attendance_deduction`、`village_allowance` | 手工 | **可编辑**（白底） | H、I |
| 应发工资 | `gross_pay` | 公式 | 只读 | J |
| 代扣养老、代扣其他单位养老、代扣失业、代扣其他单位失业、代扣医疗基本险、大病医疗、代缴公积金 | `social_*` 七项 | 手工（第 1 步） | **可编辑** | K～P（大病并入医疗那一列） |
| 代扣代缴社保公积金合计 | `social_total` | 公式 | 只读 | Q |
| 代扣个人所得税 | `income_tax` | 公式 | 只读。只能经"税额核对"按扣缴端的数改；改过的格角上做记号 | R |
| 扣款合计、税后工资 | `deduction_total`、`after_tax` | 公式 | 只读 | S、T |
| 代扣工会经费 | `union_fee` | 公式 | 只读 | U |
| 实发工资 | `net_pay` | 公式 | 只读；小于 0 的行标红，停上去写明处理办法 | V |
| 备注 | `remark` | 手工（文字） | **可编辑** | W |

一般的规矩：`source` 是"公式""档案""薪酬标准"的列一律只读；`source = manual` 的列可编辑；月份已封账时整表只读，页头写明"已于某日由某人封账，更正请在之后的月份做补发或补扣"；不计发的人整行不可编辑。

**数据怎么进**（三条路，最后都是 `set_entries`）：

1. 改一格：双击进入编辑，回车或 Tab 确认 → `preview_entries` 校验这一格 → 没问题就 `set_entries(.., EntrySource::Single)`；有问题的格红框并写清"哪一项、为什么、怎么改"，不用弹窗。
2. 从 Excel 粘贴：Ctrl+V 之后**先弹预览**（`preview_entries` 的结果：将写入哪几格、哪几格有问题），确认后才 `set_entries(.., EntrySource::Pasted)`。只写可编辑的列，从选中的那一格起铺开。
3. 按模板导入：选一个现行表格式的文件 → `preview_sheet_import` → 确认后把预览里的 `changes` 交给 `set_entries(.., EntrySource::Imported)`。

撤销／重做是界面自己的事：界面记下每次确认过的 `changes`，撤销就是再提交一次"改回原值"的 `changes`（仍然经过 `set_entries`，所以同样有校验和日志），不在服务层另做撤销栈。

**数据怎么出**：页面显示一律来自 `payroll(month)`（`PayrollView`），界面不自己算任何一格；导出走 `export_payroll`、`export_pay_slips`。身份证号在 `PayrollView` 里是掩码的；导出完整值要单独勾选、二次确认。

### 3.8 新增的字典、操作类型、对象种类

都预置在 `hr-app` 的 `seed.rs`（WP4），编码常量在 `hr-domain` 的 `model.rs`（`codes::dict`、`codes::audit`、`codes::entity`，WP1）。同一期的做法：新类型和新取值由 `top_up` 每次启动按编码补齐，库里已有的不动。

| 类别 | 编码 | 名称 | 取值 | 维护方式 |
|---|---|---|---|---|
| 字典 | `pay_item_category` | 工资项目类别 | `input` 输入、`earning` 发放项、`deduction` 扣款项、`subtotal` 小计、`text` 文字 | 系统内置（程序依赖编码） |
| 字典 | `deduction_kind` | 扣除项目 | `child_education` 子女教育、`infant_care` 3 岁以下婴幼儿照护、`continuing_education` 继续教育、`housing_loan` 住房贷款利息、`housing_rent` 住房租金、`elderly_support` 赡养老人、`other` 其他扣除 | 预置可改 |
| 字典 | `pay_off_reason` | 不计发原因 | `secondment` 借调、`unpaid_leave` 停薪留职、`long_sick` 长期病假、`deferred` 入职当月缓发、`other` 其他 | 预置可改；取值待问题 23 |
| 操作类型 | `calculate` | 计算工资 | — | 系统内置 |
| 操作类型 | `close_period` | 封账 | — | 系统内置 |
| 操作类型 | `tax_check` | 税额核对 | — | 系统内置 |
| 操作类型 | `adjust` | 一次性发放与补差 | — | 系统内置 |
| 操作类型 | `replay` | 复算核对 | — | 系统内置 |
| 对象种类 | `pay_period`、`pay_member`、`pay_entry`、`pay_item`、`pay_rule`、`salary_standard`、`pay_adjustment`、`tax_deduction`、`tax_opening`、`pay_snapshot` | — | — | 写进 `audit_log.entity_type` |

字典合并时改写引用的清单（`crates/hr-storage/src/repo/dict.rs:26` 的 `REFERENCES`）要加两行：`deduction_kind` → `tax_deduction.kind`，`pay_off_reason` → `pay_member.off_reason`（WP2）。**后一行只能改写编辑中月份的名单行**（修订版，存储与服务分册 0.2 第 5 条）：合并是 `UPDATE`，已封账月份的行会被封账触发器拒绝、整个合并事务跟着回滚，所以 `REFERENCES` 的每一行要多带一个附加条件。

## 四、工作包拆分

### 4.1 拆分规则

1. **顺序**：先小验证（WP0）→ 契约与迁移（WP1～WP4）→ 领域计算（WP5～WP8）→ 服务层（WP9～WP19）→ 界面（WP20～WP32）→ 一期的改动（WP33～WP36）→ 交付（WP37～WP42）。小验证排最前，因为它的结论决定工资表页面怎么做；界面分册要把"就地编辑"和"弹出小表格窗口"两种做法都写出来。
2. **一个文件在同一时间只属于一个包。**可以并行的包（`可并行` 里互相列出的）之间**没有共同文件**。两个包要同时做，必须**互相**出现在对方的"可并行"里；只列在一边的、两边都没列的，一律按顺序做（排期不要自己推断可以并行，修订版写明）。有两种归属：
   - **独占**：整个第 1 步期间只有这一个包改它。所有"登记文件"（各 crate 的 `lib.rs`、模块的 `mod.rs`、一期的测试清单）都是独占的，由它的归属包**一次建好全部空壳**（空的模块文件只有一行用途说明，能编译），之后的包只填自己那个文件，不再碰登记文件。
   - **接力**：同一个文件由一条链上的包先后修改——工资表页面的 `payroll.rs` 和 `payroll/view.rs`（WP21 → WP23 → WP24 → WP25 → WP26 → WP38）；工资规则页面的 `rules.rs` 和 `rules/view.rs`（WP30 → WP31 → WP32）；一期的 `crates/hr-ui/src/support.rs`（WP20 → WP21 → WP26）、`crates/hr-domain/src/roster.rs`（WP1 只补字面量 → WP33）、`crates/hr-app/src/seed.rs`（WP1 只补字面量 → WP4）、`crates/hr-app/src/rosters.rs`（WP33 → WP37）；做追加包时 `tax.rs` 再改一次。链上的包必须一个做完再做下一个，不并行；**链上后一个包的"依赖"里要写上前一个**（修订版，评审意见 2），只靠"可并行"里没列对方不够。

   "可并行"是对称的：甲列了乙，乙那一行也列了甲（下面各包的清单已经照此对齐）。WP35、WP36 写的"任何不碰……的包"也是对称的，交给排期的结构化清单里按 4.3 各自那行的括注展开；别的包那一行不再逐个写它们。
3. **量级**：小 = 一次会话；中 = 一到两次会话；大 = 两次会话。大包已经按文件拆到不能再拆为止（例如整月计算和单人公式分成 WP6、WP7），再做不动就在评审里提出拆法，不要硬撑。
4. **每个包**：改完立刻跑自己的验收命令；交付时附改动清单（新增 / 修改 / 删除了哪些文件与逻辑）和测试结论（通过数 / 失败数 / 未验证项）。写几百行以上的文件，先写到仓库外的临时文件，看一眼开头和末尾再拼进源文件（`AGENTS.md` 第 10 节）。
5. **条件包**：WP33、WP34 只在问题 13 答复"内退由系统发"时做；WP35 在使用者要改默认的名单口径时做；"奖金单独计税"只在问题 2 答复"单独计税、且发放在启用之后"时作为追加包做（改 WP5 的 `tax.rs`，由做过 WP5 的人在 WP5 之后做）。
6. **一期的测试文件**（`crates/hr-app/tests/service.rs`、`crates/hr-storage/tests/storage.rs`、`crates/hr-ui/tests/` 下已有的各文件）只在 2.8 表里列出的包里改。别的包发现一期测试挡路，先停下来在评审里说明，由总设计确认归属，不要悄悄改。

### 4.2 文件归属表

路径都相对仓库根目录。"接力"后面列的是链的顺序。根 `Cargo.toml` 和 `Cargo.lock` 第 1 步**不改**（修订版：小验证并进了现成的验证工程，不再新增 workspace 成员）。

| 文件 | 新增 / 修改 | 归属 |
|---|---|---|
| `spikes/p0-validation/src/editable.rs`、`src/editable_main.rs`、`tests/editable_grid.rs` | 新增 | WP0 独占 |
| `spikes/p0-validation/Cargo.toml`（加一个 `[[bin]] name = "editable-grid"`）、`src/lib.rs`（登记 `pub mod editable;`） | 修改（只这两处；`unsafe` 仍然只许在它现成的 `src/win.rs`，WP0 只调用那里现成的 `hwnd_of`、`capture_window`、`post_chars`，不给它加函数、不新增 `unsafe`——第 2 轮修订） | WP0 独占 |
| `docs/phase2-dev/grid-spike.md`、`docs/screenshots/phase2-spike-*.png` | 新增 | WP0 独占 |
| `crates/hr-domain/src/lib.rs`、`src/model.rs` | 修改 | WP1 独占 |
| `crates/hr-domain/src/pay_model.rs` | 新增 | WP1 独占 |
| `crates/hr-domain/src/pay_rule.rs` | 新增（WP1 建空文件） | WP3 独占 |
| `crates/hr-domain/src/payroll.rs` | 新增（WP1 建空文件） | WP6 独占 |
| `crates/hr-domain/src/payroll_run.rs` | 新增（WP1 建空文件） | WP7 独占 |
| `crates/hr-domain/src/tax.rs` | 新增（WP1 建空文件） | WP5 独占（追加包"奖金单独计税"接力） |
| `crates/hr-domain/src/snapshot.rs` 及 `src/snapshot/` 下的样例 | 新增（WP1 建空文件） | WP8 独占 |
| `crates/hr-domain/src/money.rs` | 修改 | WP3 独占 |
| `crates/hr-domain/src/roster.rs` | 修改 | 接力：WP1（只给 `:1043-1046` 测试里的 `ItemAttrs` 字面量补 `pay: None`）→ WP33（条件包） |
| `crates/hr-domain/src/mask.rs`、`src/params.rs` | 修改 | WP36 独占 |
| `crates/hr-storage/migrations/004_payroll.sql`、`src/repo/pay.rs` | 新增 | WP2 独占 |
| `crates/hr-storage/src/migrate.rs`、`src/repo/mod.rs`、`src/repo/dict.rs`、`src/lib.rs`、`tests/storage.rs` | 修改 | WP2 独占 |
| `crates/hr-app/src/lib.rs` | 修改（只加 `pub mod pay;`） | WP9 独占 |
| `crates/hr-app/src/pay/mod.rs`、`view.rs`、`input.rs` | 新增 | WP9 独占 |
| `crates/hr-app/src/pay/` 下其余 13 个文件 | 新增（WP9 建空文件并登记） | 各自独占：`periods.rs` WP10、`entries.rs` WP11、`standards.rs` WP12、`tax_data.rs` WP13、`rules.rs` WP14、`adjustments.rs` WP15、`tax_check.rs` WP16、`closing.rs` WP17、`standards_import.rs` WP18、`tax_import.rs` 和 `sheet_import.rs` WP19、`export.rs` WP37、`slips.rs` WP38 |
| `crates/hr-app/src/service.rs`、`tests/service.rs` | 修改（`service.rs:436` 那行固定的时间戳不要动——演示库的月份和全部工资相关测试的期望值都跟着它） | WP4 独占 |
| `crates/hr-app/src/seed.rs` | 修改 | 接力：WP1（只给 `:40-43`、`:59-62` 的两处 `ItemAttrs` 字面量补 `pay: None`）→ WP4 |
| `crates/hr-app/src/status.rs`、`src/records.rs`、`src/import/normalize.rs`、`src/import/validate.rs`、`src/import/write.rs` | 修改 | WP33 独占（条件包） |
| `crates/hr-app/src/rosters.rs` | 修改（只把导出要用的 `Styles`、`write_workbook`、`with_extension`、`column_width`、`yuan` 改成 `pub(crate)`，不改逻辑） | 接力：WP33（条件包，做了就顺手改）→ WP37（WP33 跳过时由它改；WP33 做了它就不碰这个文件） |
| `crates/hr-app/src/sample.rs`、`examples/sample_db.rs` | 修改 | WP39 独占 |
| `crates/hr-app/src/sample/pay.rs` | 新增（可选：`sample.rs` 已经 1,900 多行，工资示例拆到这里） | WP39 独占 |
| `crates/hr-app/examples/reconcile.rs` | 新增 | WP40 独占 |
| `crates/hr-app/tests/pay_*.rs` 与 `tests/fixtures/pay_*` | 新增 | 各服务包自己的，文件名见各包 |
| `crates/hr-ui/src/nav.rs`、`src/pages/mod.rs`、`src/shell.rs`（只改 `go`）、`tests/a11y_ids.rs`（只加四个页面）、`tests/shell.rs` | 修改 | WP20 独占 |
| `crates/hr-ui/src/support.rs` | 修改 | 接力：WP20（给 `Go` 加变体 `Go::SalaryStandard(EmployeeId)`，`:744`）→ WP21（挪入 `export_dir`）→ WP26（加多选字段 `pick_many_field`） |
| `crates/hr-ui/src/pages/roster.rs` | 修改（只把私有的 `export_dir`〔`:88`〕挪到 `support.rs`） | WP21 独占 |
| `crates/hr-ui/src/pages/pay/mod.rs` | 新增 | WP20 独占 |
| `crates/hr-ui/src/pages/pay/` 下其余 15 个文件 | 新增（WP20 建空文件或空壳页面并登记） | 见下面几行 |
| `crates/hr-ui/src/pages/pay/payroll.rs`、`payroll/view.rs` | 新增 | 接力：WP21 → WP23 → WP24 → WP25 → WP26 → WP38（工资条按钮） |
| `crates/hr-ui/src/pages/pay/payroll/dialogs.rs` | 新增 | WP21 独占 |
| `crates/hr-ui/src/pages/pay/payroll/editing.rs` | 新增 | WP23 独占 |
| `crates/hr-ui/src/pages/pay/payroll/close_dialogs.rs` | 新增 | WP24 独占 |
| `crates/hr-ui/src/pages/pay/tax_check.rs` | 新增 | WP25 独占 |
| `crates/hr-ui/src/pages/pay/adjustment.rs` | 新增 | WP26 独占 |
| `crates/hr-ui/src/pages/pay/standards.rs`、`standards/view.rs` | 新增 | WP27 独占 |
| `crates/hr-ui/src/pages/pay/standards_import.rs` | 新增 | WP28 独占 |
| `crates/hr-ui/src/pages/pay/tax_data.rs` | 新增 | WP29 独占 |
| `crates/hr-ui/src/pages/pay/rules.rs`、`rules/view.rs` | 新增 | 接力：WP30 → WP31 → WP32（后两个包只加入口） |
| `crates/hr-ui/src/pages/pay/tax_table.rs` | 新增 | WP31 独占 |
| `crates/hr-ui/src/pages/pay/items.rs` | 新增 | WP32 独占 |
| `crates/hr-ui/src/lib.rs` | 修改（只加 `pub mod editable_grid;`——公开只是为了让 `tests/` 下的集成测试够得着，别的 crate 不许用；修订版，评审意见 9） | WP22 独占 |
| `crates/hr-ui/src/editable_grid.rs`（可带 `editable_grid/` 子目录） | 新增 | WP22 独占 |
| `crates/hr-ui/src/pages/employees/records.rs`、`src/pages/employees/panes.rs`、`src/pages/status_change/form.rs` | 修改 | WP34 独占（条件包） |
| `crates/hr-ui/src/pages/dictionary.rs`（可加 `src/pages/dictionary/pay_attr.rs`） | 修改 | WP35 独占 |
| `crates/hr-ui/src/pages/parameters/structured.rs` | 修改 | WP36 独占 |
| `crates/hr-ui/tests/table_heights.rs` | 修改 | WP41 独占 |
| `crates/hr-ui/tests/pay_*.rs` | 新增 | 各界面包自己的，文件名见各包。**每个对话框的无障碍叠画测试写在自己那个 `tests/pay_*_ui.rs` 里**（各自调 `simulate_accessibility_activation`，同一期 `tests/a11y_ids.rs:65-71` 的画法），`a11y_ids.rs` 只加四个页面（修订版，评审意见 3） |
| `docs/screenshots/phase2-<页面>-*.png` | 新增 | 各页面包自己的截图（文件名带页面名；文件名按契约的前缀 `phase2-`，截图的编号只写进 `acceptance.md` 的索引——交付分册问题 3 定了用这种写法） |
| `docs/phase2-dev/acceptance.md` | 新增 | WP42 独占 |
| `docs/phase1-design.md` | 修改（只在末尾新开一节，不改旧文） | WP42 独占 |
| `AGENTS.md` | 修改：只第 0 节的进度、第 10 节的新增踩坑 | WP42 独占 |

`pages/pay/` 下 16 个文件的清单：`mod.rs`、`payroll.rs`、`payroll/view.rs`、`payroll/dialogs.rs`、`payroll/editing.rs`、`payroll/close_dialogs.rs`、`tax_check.rs`、`adjustment.rs`、`standards.rs`、`standards/view.rs`、`standards_import.rs`、`tax_data.rs`、`rules.rs`、`rules/view.rs`、`tax_table.rs`、`items.rs`。

### 4.3 工作包明细

#### WP0 可编辑表格小验证

- **做完的样子**：在 `spikes/p0-validation` 里加一个小程序（新的二进制 `editable-grid`；修订版改，原来写的是另起一个工程），弹真实窗口，里面是一张 30 行 × 27 列的编造数据表：左侧四列固定，其余横向滚动；双击改一格；Tab／Enter 跳到下一格并跳过只读列；Ctrl+V 整块粘贴时先弹预览（将写入哪几格、哪几格有问题），确认后才写入；Ctrl+Z 撤销、Ctrl+Y 重做；表格有真正的高度（容器的写法和一期"表格要有高度"的做法同构）；模拟无障碍激活后编号不重复。结论写进 `docs/phase2-dev/grid-spike.md`：哪些做成、哪些没做成，工资表页面采用做法 A（就地编辑）还是做法 B（弹出一个小表格窗口编辑）；做法 B 附一张草图和它的限制。
- **量级** 中　**依赖** 无　**可并行** WP1
- **文件**（修订版改：并进第 0 期的验证工程，不另起工程）：新增 `spikes/p0-validation/src/editable.rs`（表格页面的状态和绘制，`pub`，测试要驱动它）、`src/editable_main.rs`（新的二进制 `editable-grid`：弹真实窗口；带 `--shot <输出目录>` 时落两张截图后退出）、`tests/editable_grid.rs`；修改 `spikes/p0-validation/Cargo.toml`（加 `[[bin]] name = "editable-grid"`）和 `src/lib.rs`（登记 `pub mod editable;`）；另新增 `docs/phase2-dev/grid-spike.md`、`docs/screenshots/phase2-spike-*.png`。**不动根 `Cargo.toml`，不新增 `unsafe`**（`AGENTS.md` 第 3 节的例外只点了这一个工程；另起一个工程就得改第 3 节，那要使用者确认）。原有的 `main.rs`、`app.rs`、`autopilot.rs`、`tests/ui.rs` 一行不改。
- **截图怎么拍**（第 2 轮修订，评审意见 4）：`--shot` 时**由程序自己把页面置成目标状态**——调 `editable.rs` 上现成的方法（先让某一格进入编辑，截一张；再打开粘贴预览，再截一张），每一张用 `src/win.rs` 里现成的 `capture_window`（`spikes/p0-validation/src/win.rs:32`）；这和第 0 期自动巡航的驱动方式一样（`autopilot.rs:59` 起全是 `update(cx, ..)` 调应用的方法，不投递消息）。**不投递鼠标消息**：`win.rs` 里只有 `hwnd_of`（`:21`）、`capture_window`（`:32`）、`post_chars`（`:102`）三个函数，没有投递鼠标的代码（核对过全文，118 行）；要投递就得往里加函数，和"不新增 `unsafe`"冲突，所以明确选"不投递"。要往输入框送字时用现成的 `post_chars`。"双击进入编辑"在真实窗口里的样子只能由使用者人工试（和中文输入法一起，1.6 第 6 条），结论文档里写明"自动截图没有覆盖双击"。
- **验收**：`cargo test -p p0-validation --test editable_grid` 通过，逐条覆盖上面每一种操作；原有的 `cargo test -p p0-validation` 照旧通过；两张真实窗口截图（1366×768、最大化；一张正在编辑一格，一张粘贴预览打开）放好——**运行前告知使用者**；截图过程不投递任何鼠标消息，不移动使用者的指针、不占剪贴板；结论文档写完。
- **风险与注意**：第 0 期已经验证过"双击编辑、回车保存并下移、Ctrl+V 整块粘贴"（`docs/p0-validation.md:112-120`，代码 `spikes/p0-validation/src/app.rs:552-684`，测试 `spikes/p0-validation/tests/ui.rs:76-135`），照搬过来当起点，**不要重做**——现在在同一个工程里，能直接调用的直接调用；本次只补 Tab 跳格、粘贴预览、撤销重做、固定列、无障碍编号，外加"表格有真正的高度"（容器写法和一期同构：放表格的卡片 `flex_1().min_h_0()`，表格一侧 `h_full`，`AGENTS.md` 第 10 节"`div()` 默认是块布局"那一条）。**和一期 `table_fit::host` 放在一页里是不是真的共存，这里查不了**：它是 `hr-ui` 的 `pub(crate)` 函数（`crates/hr-ui/src/table_fit.rs:222`；`crates/hr-ui/src/lib.rs:14` 的 `mod table_fit;` 没有公开），验证工程也不依赖 `hr-ui`——这一条挪到 WP22 的验收（`the_grid_gets_real_height_inside_table_fit_host`）。编写本文时在本机组件库源码里核到的接口：`TableEvent::DoubleClickedCell` / `SelectCell` / `ColumnWidthsChanged`（`组件库 src/table/state.rs:91-131`）；单元格之间可用方向键和 Tab 导航（`:350` 的说明）；`Column::fixed_left()` / `fixed_right()`，左固定的列必须排在最前（`组件库 src/table/column.rs:164-181`）；`frozen_rows` 只冻结**前导行**（`state.rs:668-674`），所以合计行不能靠它钉在表格底部，要画在表格下面单独一行。读剪贴板用 `cx.read_from_clipboard()`（`spikes/p0-validation/src/app.rs:643`）。单元格里放编辑框必须给唯一编号（`AGENTS.md` 第 10 节"元素编号要显式"）。中文输入法在单元格里只能人工试，请使用者在验证时顺手测一次（1.6 第 6 条）。

#### WP1 领域：工资数据结构与编码

- **做完的样子**：`hr-domain` 里有了 3.1、3.2 定义的全部结构、枚举和编码常量（含 `codes::pay_item::CUSTOM_PREFIX`，第 2 轮修订）；`lib.rs` 登记了六个新模块（其中五个先建成只有一行用途说明的空文件）；`ItemAttrs` 多了 `pay` 字段，旧库里的属性 JSON 照样读得出来；`define_id!` 派生了 `Serialize, Deserialize`；三处完整的 `ItemAttrs` 字面量补上了 `pay: None`，所以其余三个 crate 照旧编译、clippy 照旧通过（修订版，评审意见 1）。
- **量级** 小　**依赖** 无　**可并行** WP0
- **文件**：新增 `crates/hr-domain/src/pay_model.rs` 和五个空文件 `pay_rule.rs`、`payroll.rs`、`payroll_run.rs`、`tax.rs`、`snapshot.rs`；修改 `src/lib.rs`、`src/model.rs`；另外**只补字面量、不改别的**：`src/roster.rs`（`:1043-1046`，测试里的一处）、`crates/hr-app/src/seed.rs`（`:40-43`、`:59-62`）——各加一行 `pay: None`（修订版；这两个文件之后分别归 WP33、WP4）。
- **验收**：`cargo test -p hr-domain`、**`cargo clippy --workspace --all-targets -- -D warnings`**（修订版：原来写的是 `cargo check --workspace`，硬门禁是 clippy 这一条）——每个枚举 `as_str` / `parse` 往返；`PayMonth`、`TaxPeriod` 的月末、跨年加减、`tax_year`、`is_first_of_year`；`default_policy` 对六个状态编码的默认值；不带 `pay` 的旧属性 JSON 反序列化成 `None`；`PayMonth` 和 `TaxPeriod` 是两个类型（编译期就传错不了）；`codes::pay_item::CUSTOM_PREFIX` 的值是 `custom_`，并且和预置的工资项目编码（3.4）没有一个以它开头（第 2 轮修订）。
- **风险与注意**：`define_id!` 是局部宏（2.1 末尾），本包只给它加派生；新编号类型 10 个（`PayItemId`、`PayRuleId`、`SalaryStandardId`、`PayPeriodId`、`PayMemberId`、`PayEntryId`、`PayAdjustmentId`、`TaxDeductionId`、`TaxOpeningId`、`SnapshotId`）；`ItemAttrs` 的完整字面量仓库里有且只有三处（`crates/hr-domain/src/roster.rs:1043`、`crates/hr-app/src/seed.rs:40`、`:59`），漏一处 `hr-domain` 或 `hr-app` 就编译不过。

#### WP2 迁移 004 与存储读写

- **做完的样子**：一期的库（演示库的**副本**、测试里造的旧库）启动后多出十张空表，升级前有一份 `pre-migrate-` 备份；`hr-storage` 里每张表都有查、插、改、作废的函数和 `Storage` 上的同名方法；字典合并会改写新表里的引用（「不计发原因」那一行只改编辑中月份的名单行）；状态不是编辑中（已封账或已作废）的月份，名单、工资表、补差记录在 SQL 层面写不进去；已封账的月份改不回编辑中（修订版）。
- **量级** 中　**依赖** WP1　**可并行** WP3、WP5
- **文件**：新增 `crates/hr-storage/migrations/004_payroll.sql`、`src/repo/pay.rs`；修改 `src/migrate.rs`、`src/repo/mod.rs`、`src/repo/dict.rs`、`src/lib.rs`、`tests/storage.rs`。
- **验收**：`cargo test -p hr-storage`——十张表的读写往返（每个字段写进去再读出来相等）；唯一约束（未作废的里面唯一、同一个公式只有一个启用项目）；外键（引用不存在的员工被拒）；迁移 003 的两个测试改成 `[3, 4]` 后通过；新建库的表清单含十张新表；从 003 的库升级：备份文件在、旧表旧数据不变；已封账**和已作废**的月份写 `pay_member` / `pay_entry` / `pay_adjustment` 被触发器拒绝，`open` 时不受影响；把 `closed` 的月份改成 `open` 被拒绝；合并「不计发原因」的两个取值时编辑中月份的 `pay_member.off_reason` 被改写，库里同时有已封账月份时合并不失败（修订版）；`pay_item` 的 `export_header` 读写往返。
- **风险与注意**：只追加、不改旧表的数据（2.5）；`pay_entry` 的触发器要经 `pay_member` 找月份；存储函数不做业务校验。

#### WP3 领域：规则登记与取值、金额取整工具

- **做完的样子**：`pay_rule.rs` 里有 3.5 的参数清单、校验和按月份取值；`money.rs` 多了两个取整函数；缺参数时的报错说清去哪里填；预扣率表的三个类型（`WithholdingBracket`、`WithholdingTable`、`TaxParams`）和结构化参数的编解码函数也定义在这里（修订版，领域分册 5.2 第 3 条、界面分册 8.1 第 3 条）。
- **量级** 中　**依赖** WP1　**可并行** WP2、WP4
- **文件**：填写 `crates/hr-domain/src/pay_rule.rs`；修改 `src/money.rs`。
- **验收**：`cargo test -p hr-domain`——每个键的合法、非法值各至少一例；`effective` 取"不晚于"的最新一条、作废的跳过；**1 月发放的 12 月工资表用旧的比例，2 月发放的 1 月工资表用新的**（二期方案 5.8 的单元测试）；`default_pay_date` 对 31 号、2 月的月末、跨年（12 月工资次年 1 月发）三种情况；`decimal_to_cents` 五也进位（1.005 → 101，-1.005 → -101）；`round_to_multiple` 到元、到十元各三种方法；`pay.holidays` 没有任何版本时 `resolve` 不报错、当成空清单（修订版）；`pay.close_change_ratio` 的合法、非法值各一例，**没有任何版本时 `resolve` 也不报错、`close_change_ratio` 是 0.10**（第 2 轮修订，评审意见 3——它只管封账确认框的标黄，不能因为没点"填入"就算不了工资）；结构化参数（预扣率表、扣除标准、节假日）的值文本编解码往返，非法文本报错（修订版）。
- **风险与注意**：比例的上限定下来并写进领域分册；三种取整方法对负数的约定（四舍五入远离零、向下、向上）写进领域分册并在测试里盯住。

#### WP4 预置：工资项目、三种字典、五种操作类型

- **做完的样子**：新库第一次启动就有 3.4 的工资项目和 3.8 的字典、操作类型；已有的库（演示库副本）启动后按编码补齐缺的，改过名、调过顺序的项目一律不动；操作日志页能显示新操作类型的名称。
- **量级** 小　**依赖** WP1、WP2　**可并行** WP3、WP5
- **文件**：修改 `crates/hr-app/src/seed.rs`（三种字典、五种操作类型；新增补齐工资项目的函数）、`src/service.rs`（`open_with` 里调用它，`crates/hr-app/src/service.rs:413-415`）、`tests/service.rs`（字典数量 20 → 23；新增"工资项目只补缺、不覆盖"）。
- **验收**：`cargo test -p hr-app`。
- **风险与注意**：`crates/hr-app/tests/service.rs` 只属于这个包（4.1 第 6 条）；预置列名的文字没有和现行表逐字核对（1.6 第 1 条）；`export_header` 预置时都是空的（3.4）；`crates/hr-app/src/service.rs:436` 那行固定的时间戳不要动（2.8；`seed.rs` 里 WP1 先补过两处字面量，本包再改别的）。

#### WP5 领域：个税累计预扣

- **做完的样子**：`tax.rs` 实现了 3.3 的函数；二期方案第 8 章点名的个税边界用例全过。
- **量级** 中　**依赖** WP3　**可并行** WP2、WP4
- **文件**：填写 `crates/hr-domain/src/tax.rs`。
- **验收**：`cargo test -p hr-domain tax`——收入为 0；刚好落在税率档的分界点上（累计应纳税所得额 36,000.00 按 3%，多 1 分按 10% 减速算扣除数）；纳税年度的第一个税款所属期累计重新起算；12 月工资次年 1 月发放归下一年的第一个税款所属期；同一税款所属期两笔：减除费用只计一次、专项扣除按两笔的合计、第二笔 = 合并税额 − 第一笔；累计应纳税所得额为负时本期税为 0、不退；本笔的税不会是负数；`claims_month = false` 的那一笔不再加一个月的减除费用。
- **风险与注意**：两个公式照二期方案 5.4；预扣率表是参数不是常量；"累计收入不超过 6 万元暂不预扣"的简化规定第 1 步不做（二期方案 5.4）；问题 2 的答复要单独计税时在本包之后追加。

#### WP6 领域：算薪公式

- **做完的样子**：`payroll.rs` 实现了 3.3 的单人公式；一个年薪制的人、一个固定月金额的人各手算一遍，数对得上。
- **量级** 中　**依赖** WP5
- **文件**：填写 `crates/hr-domain/src/payroll.rs`。
- **验收**：`cargo test -p hr-domain payroll`——`check_segments`：重叠、负数、截止早于生效各报错；`standard_for`：月初生效、月末截止、两段无缝；`paid_days`：跨周末、含节假日、起止同一天；`proration`：整月返回 None、两种折算方式、21.75；`apply_ratio`：年度薪酬 180,000.00 × 40% ÷ 12 = 6,000.00、× 60% × 30% ÷ 12 = 2,700.00、不足月乘系数、只在最后取整一次；`monthly_amount` 的折算；`union_fee`：税后工资 8,854.32 → 基数取整到十元 8,850.00 → × 0.5% = 44.25 → 到元 44.00，基数取应发时另算；基数不大于 0 时经费是 0（使用者 2026-12-26 定"负数时按 0"，当天改的；修订版加的补充口径 B 原先写的是照公式算出 −3.00）；`round_item` 对六种取整方式（公积金到元、四舍五入：1,234.40 → 1,234.00，1,234.56 → 1,235.00）。
- **风险与注意**：`Decimal` 的 28 位精度够用，但**不要**拿一个先取过整的数再去乘下一个比例。

#### WP7 领域：整月计算

- **做完的样子**：`payroll_run.rs` 的 `calculate` 把 3.3 列的 11 步串起来；给一段编造的 `PeriodInput` 得到确定的 `PeriodOutput`；算不出来的人不影响别人；实发为负金额照算（提醒由服务层生成）；被按扣缴端的数改过的 R 进 S、T、U、V 和合计（修订版）。
- **量级** 大　**依赖** WP6
- **文件**：填写 `crates/hr-domain/src/payroll_run.rs`。
- **验收**：`cargo test -p hr-domain payroll_run`——年薪制一人（F 到 V 每一格的期望值写死）；固定月金额一人（只有固定发放额，F、G 为空）；驻村补贴计入应发、考勤扣款从应发里减（默认口径问题 3、4）；"其他单位代缴"两项进 Q 不进累计专项扣除（问题 6）；不计发的人各项为空、不进合计；没有薪酬标准的人进 `problems`、别人照算；并入当月的补发进 R 不进 J；不计税的补发进 V 不进 R；实发为负金额照算、`net_cents` 是负数（`PeriodOutput` 没有 `warnings`，提醒由服务层生成——第 2 轮改正，评审意见 1）；合计只加计发的人；同一段输入算两遍结果逐项相同；`overrides` 里有 `income_tax` 时 R 采用它、系统数照算、输出的 `overrides` 里有它，S、T、U、V 按采用后的 R 算（修订版）；勾了"计入应发"的补发只进一次应发和累计收入；勾了"计入工会经费基数"的补差进工会经费的基数；税款差额只进实发；`tax_amounts` 对 L1、补发、补扣、不计税的发放、不计发的人各算一遍，结果和第 7 步传给 `tax_for_period` 的"本笔的三项"一致（不计发的人三项都是 0）；把固定工资的"计入应发"关掉、计税属性改成"计入应税收入"的 `PeriodInput`：固定工资不进 J、进实发、进计税收入——`tax_amounts` 对公式发放项和手工发放项一视同仁（第 3 轮修订，评审意见 1）；调整记录的四条防呆（"单独计税"、税款差额的计税方式和两个勾选、不计税记录的勾选、不计税没有名目）各让这个人进 `problems`、`field` 是 `adjustment`（这两项第 2 轮修订）；整月的四种检查（编码重复、公式槽、重复的人、缺参数）各返回 `Err`（修订版）。
- **风险与注意**：`PeriodInput` 的字段都要能序列化（WP8 靠它；`Date`、`YearMonth` 用文本适配，2.6）；不要在 `calculate` 里读时钟或查库。

#### WP8 领域：快照与复算

- **做完的样子**：`snapshot.rs` 能把一个人的输入编成 JSON 再解回来，复算结果和封账时存的逐项一致；仓库里带一份编造的快照样例，测试每次都重算。
- **量级** 小　**依赖** WP7
- **文件**：填写 `crates/hr-domain/src/snapshot.rs`；样例 JSON 放 `crates/hr-domain/src/snapshot/` 下，用 `include_str!` 引进来。
- **验收**：`cargo test -p hr-domain snapshot`——编解码往返；样例重算一致；故意改一个手工项后复算报出差异（项目编码、存的数、重算的数）；格式版本认不出来时报错不猜；带 `#[serde(default)]` 的字段缺失时能读；快照文本里的日期是 `YYYY-MM-DD`、年月是 `YYYY-MM`，编号类型能编解码（修订版）。
- **风险与注意**：样例里的数据全部编造；以后改了公式要升 `SNAPSHOT_FORMAT` 并更新样例，评审时看得到。

#### WP9 服务层骨架与输入装配

- **做完的样子**：`hr-app` 有了 `pay` 模块（16 个文件，本包只写 `mod.rs`、`view.rs`、`input.rs`，其余建成空文件并登记）；`ensure_editable` 和"把一个月份要用的输入从库里取齐、装成 `PeriodInput`"的函数写好。这是全流程里最难的一块：薪酬标准、名单、手工项、扣除记录、期初累计数、之后各已封账税款所属期的累计、同一税款所属期里别的月份，都要取对。
- **量级** 大　**依赖** WP8、WP2、WP4
- **文件**：新增 `crates/hr-app/src/pay/mod.rs`、`view.rs`、`input.rs` 和 13 个空文件（`periods.rs`、`entries.rs`、`standards.rs`、`tax_data.rs`、`rules.rs`、`adjustments.rs`、`tax_check.rs`、`closing.rs`、`standards_import.rs`、`tax_import.rs`、`sheet_import.rs`、`export.rs`、`slips.rs`）；修改 `crates/hr-app/src/lib.rs`（只加 `pub mod pay;`）；新增 `tests/pay_input.rs`。
- **验收**：`cargo test -p hr-app --test pay_input`——给两个人（一个年薪制、一个固定月金额，薪酬标准由测试插入）装配出 `PeriodInput`，逐字段核对；期初累计数加之后两个已封账月份 → `history` 的五项；同一税款所属期两份工资表 → `sibling`、`already_withheld_cents`、`claims_month`；年中入职的人 `employed` 的起止日、整月的人为 None；`ensure_editable` 对已封账月份返回 2.3 里那句固定的提示；`overrides` 取 `origin = override` 的格；封账之后才登记、起始月落在已封账税款所属期的扣除记录——`history` 的其他扣除按"应扣"算（不取快照当时记的数；手工填的"其他扣除"项仍取快照），本笔的 `extra_deduction_cents` 把前几笔少认领的补上（封账演练 ⑥ 的 926.90 → 526.90 那个数，交付分册 5.3；存储与服务分册 3.4）；同一期的前几笔里不计发的那些笔不算"认领过"——它那一格是 0，后一笔按应扣月合计认领（第 2 轮修订）；**不计发的人 `tax` 整个装配成零**（`history` 全零、`sibling = None`、`already_withheld_cents = 0`、`claims_month = true`、`extra_deduction_cents = 0`，只有 `agent_tax_cents` 照名单行；第 2 轮修订）；从已封账月份的快照取回一笔的收入、专项扣除、手工的其他扣除时调用 `payroll_run::tax_amounts`，结果和当时第 7 步用的一致（第 2 轮修订，领域分册 1.3）；任职受雇月份数按税款所属期数、不计发的月份也算（补充口径 A）；挂了税款差额的原月份，它的已预扣税额 = 存下的 R − 税款差额之和（修订版，评审意见 7）。
- **风险与注意**：装配只读不写；`EmployeePayInput` 里不放身份证号；任职受雇月份数怎么数（按税款所属期里有没有这个人的工资月份）写进服务分册。

#### WP10 服务：工资月份与名单

- **做完的样子**：能新建月份（带出名单、计划发放日期、税款所属期）、作废误建的月份、重新取名单、关掉或恢复某人的计发并选原因、手工加入、看名单与在职名册的差异、填实发为负的处理说明；每个操作都有日志。
- **量级** 中　**依赖** WP9　**可并行** WP12～WP14、WP20、WP22
- **文件**：填写 `crates/hr-app/src/pay/periods.rs`；新增 `tests/pay_periods.rs`。
- **验收**：`cargo test -p hr-app --test pay_periods`——同一个月份建两次被拒；发薪日没设置时税款所属期按发放日期带出；名单是"这个月至少一天处于在岗、待岗、内退"的人，退休、未入职不进，当月离职的进；内退的人 `pay_method = monthly`；关掉计发必须选原因、不改档案状态、记日志；重新取名单保留已关掉的开关，移出的人 `active = 0` 不删除；已封账月份的重取、改开关被拒；`member_diff` 的每一处差异都能被原因解释（借调出去的人 = 不计发 + 原因）；老库里「在岗状态」没有工资口径属性时按默认口径取名单；`remove_member` 只对手工加入的行、置 `active = 0` 不删除、要原因、有日志；`next_period_defaults` 给出下一个月份、按发薪日带出的计划发放日期和税款所属期（没设发薪日时日期为空）——两个用例是修订版加的；下一个月份是**最后一个月份（含已作废的）的下一个月**：最新月份刚作废之后预填的仍是它下一个月，照着预填值保存能建成功（第 2 轮修订，界面分册修订说明 (2) 指出的：按原来的读法，预填的是那个作废月份，保存会被"同一个月只能建一次"拒绝）。

#### WP11 服务：工资表（取数、计算、改手工项）

- **做完的样子**：`payroll(month)` 给出页面的全部数据；"计算"把公式格算出来存下；改一格、粘贴一块、导入一个文件都走"预览 → 确认 → 写入"，保存后自动重算；公式格改不了；已封账的月份改不了；按扣缴端的数改过的 R 在重算后保留，能单独恢复。
- **量级** 大　**依赖** WP10　**可并行** WP12～WP14、WP20、WP22
- **文件**：填写 `crates/hr-app/src/pay/entries.rs`；新增 `tests/pay_entries.rs`。
- **验收**：`cargo test -p hr-app --test pay_entries`——没算过时公式格为空；算一遍后 F～V 有数、`calculated_at` 有值、`rule_versions_json` 里有每个键的版本；改考勤扣款后 J、T、V 跟着变，改过的 R 不变而 S、T、U、V 按改过的 R 算；改 `fixed_wage` 被拒；改已封账月份被拒；扣款项填负数被拒；公积金填 1,234.40 存成 1,234.00、填 1,234.56 存成 1,235.00（到元、四舍五入）并出现在 `rounded_cells`（修订版改正了例子，评审意见 5）；粘贴 3 人 × 2 格的预览列出 6 格，其中一格不是数字时 `error_cells = 1` 且整批不写；改了薪酬标准之后 `needs_recalc = true`，再算一遍变回 false；`override` 的 R 重算后不变、`system_cents` 是系统数；`clear_override` 恢复；日志里的来源（单格 / 粘贴 / 导入）和传入的 `EntrySource` 一致（修订版）；`payroll(month)` 给的每一行带着 `joined_by`（按规则带出的是 `rule`、手工加入的是 `manual`，第 2 轮修订）。
- **风险与注意**：预览和写入用同一段校验代码（同一期导入的做法，`crates/hr-app/src/import/mod.rs:9-10`）；有错整批不写。

#### WP12 服务：薪酬标准

- **做完的样子**：能按人登记一段、修改、作废；新的一段接在后面时旧的自动截止到上个月末；能看现行的一段和历史几段；保存后如果日期段落在已封账月份，返回提示。
- **量级** 中　**依赖** WP9　**可并行** WP10、WP11、WP13～WP15、WP20、WP22
- **文件**：填写 `crates/hr-app/src/pay/standards.rs`；新增 `tests/pay_standards.rs`。
- **验收**：`cargo test -p hr-app --test pay_standards`——新增一段后旧的 `effective_to` 等于新的开始的上一个月；在中间插一段、两头日期填对时通过，重叠时报错；负数、截止早于生效各报错；作废现行的一段后，前一段恢复成"一直有效"；日期段落在已封账月份时返回提示语、已封账月份存的金额不变；日志不写金额；返回的行带工号、姓名、部门名称（修订版）。

#### WP13 服务：个税资料（扣除记录、期初累计数）

- **做完的样子**：能按人、按种类登记每月扣除额和起止月份（按税款所属期），修改、作废；期初累计数按年一次保存；有追溯提示；期初累计数的小向导有默认值（`tax_opening_drafts`）、保存后带提醒（`TaxOpeningReport`）；期初累计数的文件导入第 1 步不做（1.2；修订版）。
- **量级** 中　**依赖** WP9　**可并行** WP10～WP12、WP14、WP15、WP20、WP22
- **文件**：填写 `crates/hr-app/src/pay/tax_data.rs`；新增 `tests/pay_tax_data.rs`。
- **验收**：`cargo test -p hr-app --test pay_tax_data`——同一人同一种扣除时段重叠被拒；金额为负、起始晚于结束各被拒；起始月份落在已封账的税款所属期时返回提示语、不拦、已封账月份的数不变；期初累计数同一年再保存只改清单里有的人；超过参考标准的金额给**提醒**不拦；`tax_opening_drafts` 每个没作废的员工一条、月份数不超过截至月份的月份数、已录过的标出来；`save_tax_openings` 有一行不合法时整批不写，全合法时返回写入几人和 `check_opening` 的提醒；被拒时 `Issues` 每一条的 `field` 是那个人的工号、文字前面带"某（工号）："（第 2 轮修订，界面分册 8.1 第 28 条）；库里个税参数一个版本都没有时，`check_opening` 照样被调（用参考值拼的参数）：负数、错年度、月份数超的期初累计数照样被拒，"比按累计收入算出来的还多"那条提醒的文字后面带"按参考的个税参数算的"（第 3 轮修订）；返回的扣除记录行带工号、姓名——后三项修订版加。

#### WP14 服务：工资规则与工资项目维护

- **做完的样子**："工资规则"页要的服务都有：列出每个键的各版本和参考值；按"自某月起"保存、作废一版；工资项目的增改、停用。
- **量级** 中　**依赖** WP3、WP9　**可并行** WP10～WP13、WP15、WP20、WP22
- **文件**：填写 `crates/hr-app/src/pay/rules.rs`；新增 `tests/pay_rules.rs`。
- **验收**：`cargo test -p hr-app --test pay_rules`——保存非法值被拒（错误文字来自领域层）；同键同生效月份再保存是覆盖；作废一版后取值回到前一版；停用带公式的项目被拒；两个项目抢同一个公式槽被拒并说成人话；改项目名称后工资表的列名跟着变；日志不写值；新增项目时 `code` 为空由服务层起、保存后能按编码取到（修订版）——`custom_` 加三位流水号，连着新增两个得到 `custom_001`、`custom_002`，库里已有 `custom_007` 时下一个是 `custom_008`（第 2 轮修订）。

#### WP15 服务：一次性发放与补差

- **做完的样子**：能登记一次性发放、补发、补扣（选人、金额、计税方式、原因、原月份），修改、作废；一次给多个人登记同样的一笔（`save_adjustments`，整批一个事务）；封账后才发现的税额差异记成"税款差额"，以后各月的累计跟着扣缴端走（补充口径 C）；登记后工资表的 R、V 跟着重算。后两项修订版加。
- **量级** 中　**依赖** WP11　**可并行** WP12～WP14、WP16、WP18、WP20、WP22、WP37
- **文件**：填写 `crates/hr-app/src/pay/adjustments.rs`；新增 `tests/pay_adjustments.rs`。
- **验收**：`cargo test -p hr-app --test pay_adjustments`——补发、补扣必须关联原月份、必须填原因；补扣的金额必须是负数；不计税必须选名目；只能挂在编辑中的月份；作废后重算，R 和 V 恢复；并入当月的补发让 R 变大、J 不变；不计税的补发让 V 变大、R 不变；**退票重发后累计收入不变**（二期方案第 8 章的单元测试项）；`save_adjustments` 选 3 人、其中一人不在名单里时整批不写、`Issues` 里带着那个人的工号，全过时 3 条记录、一次重算、一条日志；税款差额必须关联已封账的月份、符号和名目要对得上、只进实发；登记一笔"退还多扣的税款"后，下个月装配出的 `history.tax_paid_cents` 等于扣缴端的数、下月的 R 与扣缴端一致（评审意见 7）；作废那笔税款差额后累计变回去（修订版加）；退还的税款差额比原月份那个人"存下的 R − 已登记的税款差额"还多时被拒，文字里有那个月实际扣了多少、最多还能退多少，一笔都不写（第 2 轮修订，补充口径 C）；选"不计税"时提交上来的 `in_gross`、`in_union_base` 是真也存成 0（第 2 轮修订）；`save_adjustments` 传进来的名单里同一个人出现两行时直接拒、一笔都不写（第 3 轮修订）。

#### WP16 服务：和扣缴端核对税额

- **做完的样子**：录入或导入扣缴端算出的本期税额后，逐人列出系统数、扣缴端数、差额；有差异的可以先补录、重算；仍然有差异的用"按扣缴端的数改 R"（留痕）；封账前能查到还有几处差异没处理。
- **量级** 中　**依赖** WP11　**可并行** WP15、WP18、WP20、WP22、WP37
- **文件**：填写 `crates/hr-app/src/pay/tax_check.rs`；新增 `tests/pay_tax_check.rs`。
- **验收**：`cargo test -p hr-app --test pay_tax_check`——录入后逐人三项都有；没有扣缴端数的人计入 `without_agent_tax`；`apply_agent_tax` 后 R 等于扣缴端的数、`system_cents` 保留、`origin = override`、有日志、`unresolved` 归零；同一税款所属期两份工资表时数录在后一笔上、比对的是两份 R 之和；补录扣除后重算，差异消失的情形。

#### WP17 服务：封账、发放日期更正、快照复算

- **做完的样子**：封账前列出本月和上个月并排的人数、各项合计（变化大的标出来），该做完的事没做完时拦住并说明原因（含封账先后两条，补充口径 D）；封账后工资表、名单、补差记录改不了；可以更正实际发放日期（留痕、不改金额）；随时能用快照复算并报告一致与否。
- **量级** 大　**依赖** WP16、WP8　**可并行** WP18、WP20、WP22、WP37
- **文件**：填写 `crates/hr-app/src/pay/closing.rs`；新增 `tests/pay_closing.rs`。
- **验收**：`cargo test -p hr-app --test pay_closing`——`close_check` 在下列每种情况各给出一条拦住的原因：没算过、算完又改了输入、有人算不出来、税额核对有未处理的差异、本期最后一笔里没有扣缴端数又没写说明（说明非空时不拦）、实发为负又没填说明、同一税款所属期里工资月份在前的月份还没封账、本纳税年度里税款所属期在前的月份还在编辑中（后四项的写法修订版改全）；`CloseCheck` 里上个月的合计和变化比例算得对、超过 `pay.close_change_ratio` 的标出来、上个月不存在时没有对比；没有设置 `pay.close_change_ratio` 的库里 `close_check` 照样算得出（取参考值 0.10）；上个月还在编辑中时 `previous` 照样给、它的 `status` 是编辑中；第 ⑦ ⑧ 条成立时 `must_close_first` 里是那几个月（后三项第 2 轮修订）；`change_ratio` 是一位小数的百分数（1,000.00 → 1,123.00 得 `12.3%`）、标不标黄拿它和阈值比；`CloseCheck.change_threshold` 是同一个格式的阈值文字（没设置时是 `10.0%`），界面的说明文字直接用它；某个必需参数一版都不剩、`calculate` 返回 `Err` 时 `close_check` 也拦住，文字来自领域层、`field` 是 `close`，这时 `change_threshold` 是 `None`（第 3 轮修订）；全部解决后 `close_period` 成功：状态变 `closed`、`planned_pay_date` 写成传入的日期、快照一人一行（含不计发的人）、`closed_at` 有值、有日志；封账后改工资表、改名单、加补差都被服务层拒绝；`correct_pay_date` 改实际发放日期和税款所属期、往 `appendix_json` 追加一条、不改任何金额、有日志；`replay_period` 全部一致；把一行快照的 `result_json` 改掉后复算报出不一致。

#### WP18 服务：薪酬标准批量导入

- **做完的样子**：选一个 Excel（工号、姓名、发法、金额、生效月份），先预览（新增几条、修改几条、工号找不到几条、金额不是数字几条），确认后先备份再写入；另提供一个写工作簿的公开函数 `write_standards_workbook`，给界面测试当夹具（修订版）。
- **量级** 中　**依赖** WP12　**可并行** WP15～WP17、WP19、WP20、WP22、WP37
- **文件**：填写 `crates/hr-app/src/pay/standards_import.rs`；新增 `tests/pay_standards_import.rs`、`tests/fixtures/pay_standards.xlsx`（编造）。
- **验收**：`cargo test -p hr-app --test pay_standards_import`——预览的四种计数；有错误时 `apply` 什么都不做；`apply` 前有 `before-import-` 备份；写入后现行的一段正确衔接；日志；`write_standards_workbook` 写出的文件能被 `preview_standards_import` 读回（修订版加）。
- **风险与注意**：每行原始值的留痕可以复用一期的 `import_batch` / `import_row`（`001_init.sql:271-290`，`sheet` 一栏写导入的种类），由服务分册定；夹具数据全部编造。

#### WP19 服务：税额核对文件、扣除记录、工资表模板的导入

- **做完的样子**：三种文件都能"预览 → 确认 → 写入"：扣缴端税额（默认只认"工号、姓名、本期税额"的简单表格）、扣除记录（工号、扣除项目、每月金额、起始、结束）、现行表格式的工资表（只取手工列）。
- **量级** 中　**依赖** WP11、WP13、WP16　**可并行** WP18、WP20、WP22、WP37
- **文件**：填写 `crates/hr-app/src/pay/tax_import.rs`、`sheet_import.rs`；新增 `tests/pay_imports.rs` 和编造的夹具。
- **验收**：`cargo test -p hr-app --test pay_imports`——`.xls` 和 `.xlsx` 都能读；税额文件预览列出对得上的、工号重复的、对不上的；姓名和工号不一致时以工号为准并提醒；工资表模板文件只取手工列、预览的格式和粘贴的相同；有错整批不写；备份与日志；`write_agent_tax_workbook` 写出的文件能被 `preview_agent_tax_import` 读回（修订版加）。
- **风险与注意**：扣缴端的真实格式要等样例（问题 24）；读 `.xls` 的注意事项见 `AGENTS.md` 第 10 节。

#### WP20 界面：导航与页面登记

- **做完的样子**：左侧菜单"工资"组下出现四个页面——工资表、薪酬标准、个税资料、工资规则；组名后面不再有"第 2 期"的灰标（"社保"组照旧）；点面包屑的"工资"回到"工资表"。四个页面此刻都是空壳（中间一句"这一页还在施工中"），由后面的包逐个替换；`pages/pay/` 下 16 个文件建好并登记。`Go` 多一个变体 `Go::SalaryStandard(EmployeeId)`，外壳的 `go` 里让薪酬标准页 `pick(id)`（空壳里是空操作，WP27 做成真的；修订版：这件导航上的事归本包，不留给条件包 WP34）。
- **量级** 小　**依赖** WP9　**可并行** WP10～WP19、WP22、WP33、WP36、WP37
- **文件**：修改 `crates/hr-ui/src/nav.rs`、`src/pages/mod.rs`、`src/shell.rs`（只改 `go`）、`src/support.rs`（只给 `Go` 加变体）、`tests/a11y_ids.rs`（只加四个页面）、`tests/shell.rs`；新增 `src/pages/pay/mod.rs` 和其余 15 个空文件或空壳页面。
- **验收**：`cargo test -p hr-ui --test a11y_ids --test shell`——`Page` 多四个变体 `Payroll`、`SalaryStandards`、`TaxData`、`PayRules`，菜单编号 `nav-payroll`、`nav-salary-standards`、`nav-tax-data`、`nav-pay-rules`；`Page::home("工资")` 是 `Some(Page::Payroll)`；`Go::SalaryStandard(某人)` 让薪酬标准页收到 `pick`（空壳页记下编号即可，修订版加）；`tests/shell.rs` 里"六个一级组都在"和"组织与岗位排第 2 位"两条断言照旧成立。
- **风险与注意**：`nav.rs:174-179` 工资组的 `tag: Some("第 2 期")` 去掉；`shell.rs:471-485` 的"空组放灰"分支对工资组不再触发，这一处不用改——本包对 `shell.rs` 只改 `go`（加 `Go::SalaryStandard` 那一支，照 `Go::StatusChange` 的写法 `crates/hr-ui/src/shell.rs:363-370`）；`Pages` 结构加四个实体并在 `new`、`view` 里接上（`crates/hr-ui/src/pages/mod.rs:31-45`、`:121-145`）；无障碍编号测试的页面清单加上四个新页面（`tests/a11y_ids.rs:42-56`）；**对话框的叠画测试不写在这个文件里**，归各界面包自己的 `tests/pay_*_ui.rs`（各自调 `simulate_accessibility_activation`，同一期 `tests/a11y_ids.rs:65-71` 的画法——修订版，评审意见 3）。空壳只是为了编译和登记，WP41 验收时 `grep -rn "施工中" crates/` 必须没有输出。

#### WP21 界面：工资表页面骨架与月份操作

- **做完的样子**：进"工资表"页看到页头"某年某月工资表"加状态标签（编辑中 / 已封账），下面一行小字是计划发放日期和税款所属期；能切换月份；表格按 3.7 的列显示（只读：公式列浅灰底、手工列白底），左侧四列固定、其余横向滚动，合计行在表格下面；还没有建月份时页面中间是"本月还没有工资表"和一个"新建 ×× 工资表"的按钮。能新建月份（计划发放日期、税款所属期按 `next_period_defaults` 预填，可改）、重新取名单（说明新增、移出几人）、手工加入人员并把手工加入的移出（要原因；哪一行能移出按 `PayLineView.joined_by` 是不是 `manual` 判断，第 2 轮修订）、关掉或恢复"本月计发"并选原因；"计算"和"导出"按钮已接上服务（导出走"另存为"，要选是否导出身份证号的完整值）；已封账的月份整表只读，页头写明"已于某日由某人封账，更正请在之后的月份做补发或补扣"；两个编辑中的月份落在同一个税款所属期时有提示。
- **量级** 大　**依赖** WP20、WP10、WP11、WP22、WP37　**可并行** WP27～WP36
- **文件**：`src/pages/pay/payroll.rs`、`payroll/view.rs`、`payroll/dialogs.rs`（新建月份、手工加入、不计发原因、重新取名单的结果）——接力链的起点；另有两处一期的文件（修订版，评审意见 3）：`crates/hr-ui/src/pages/roster.rs`（只把私有的 `export_dir`〔`:88`〕挪走）和 `src/support.rs`（接住 `export_dir`，两个导出共用；`support.rs` 接力的第二环）。
- **验收**：`cargo test -p hr-ui --test pay_payroll`——空状态和"新建"按钮；新建月份的对话框里计划发放日期是服务层预填的；新建月份后页头、小字、名单行数；关掉计发要选原因、整行变灰、有日志；已封账月份只读；表格有真正的高度；真实窗口截图（1366×768、最大化、已封账、空状态四种）放 `docs/screenshots/phase2-payroll-*.png`。
- **风险与注意**：月份选择用现成的年月栏（`crates/hr-ui/src/support/date_field.rs:299`、`:399`）；尺寸从 `metrics.rs` 取；23 列在 1366×768 下放不下，靠固定列、横向滚动和列的显示隐藏（沿用一期"我的视图"的做法，`crates/hr-ui/src/pages/roster/columns_form.rs`）；合计行画在表格下面（WP0 的结论）；无头测试里中文比真实窗口窄得多，"一行放得下"只能靠截图（`AGENTS.md` 第 10 节）。

#### WP22 界面：可编辑表格组件

- **做完的样子**：`hr-ui` 里有一个可复用的可编辑表格：列声明（只读或可编辑、对齐、宽度）、当前格、双击进入编辑、Tab／Enter 跳格并跳过只读列、整块粘贴的解析和落点计算（从选中格起铺开、只写可编辑列）、每次确认一批改动时回调（页面拿去走服务层的预览和写入）、和一期 `table_fit::host` 共存（表格有高度、列宽跟着伸缩）；单元格里每个编辑框有唯一编号。
- **量级** 大　**依赖** WP0　**可并行** WP10～WP20、WP27～WP34、WP36、WP37
- **文件**：新增 `crates/hr-ui/src/editable_grid.rs`（可带 `editable_grid/` 子目录）；修改 `src/lib.rs`（只加 `pub mod editable_grid;`——公开只是为了让 `tests/` 下的集成测试够得着，模块的文档注释里写明"只给本 crate 的页面和测试用"，别的 crate 不许用；修订版，评审意见 9）；新增 `tests/editable_grid.rs`。
- **验收**：`cargo test -p hr-ui --test editable_grid`——列声明与渲染；只读列进不了编辑；Tab／Enter／方向键的落点；粘贴一块 3×4 的文本只写可编辑的格、越界的部分丢弃；每批改动回调给出的内容（行、列、原文）；模拟无障碍激活后编号不重复；**表格放进一期的 `table_fit::host` 里有真正的高度、第 0 行画出来了**（`the_grid_gets_real_height_inside_table_fit_host`——小验证的工程依赖不到 `hr-ui`，和一期"表格要有高度"的做法是不是真的共存，只在这里查得出来；第 2 轮修订，评审意见 4）。
- **风险与注意**：WP0 的结论如果是做法 B，本包做的是"弹出的小表格窗口"里用的那张表，接口不变（列声明、落点计算、每批改动的回调都一样），窗口由 WP23 做。

#### WP23 界面：工资表编辑接入

- **做完的样子**：工资表上双击可编辑的格进入编辑，回车或 Tab 确认并跳格；Ctrl+V 先弹预览（将写入哪几格、哪几格有问题），确认后才写入；有错的格红框、就地写清"哪一项、为什么、怎么改"；Ctrl+Z 撤销、Ctrl+Y 重做；有没保存的修改时切月份要先提示；"从文件导入"走同一个预览；改完立刻按服务层返回的新数据显示。
- **量级** 大　**依赖** WP21、WP22、WP11、WP19　**可并行** WP27～WP36
- **文件**：新增 `src/pages/pay/payroll/editing.rs`；接力修改 `payroll.rs`、`payroll/view.rs`；新增 `tests/pay_editing.rs`。
- **验收**：`cargo test -p hr-ui --test pay_editing`——改一格后服务层里的数变了、有日志（来源记的是"单格"，粘贴记"粘贴"，文件导入记"导入"——修订版加）；填"abc"红框说明；粘贴 3 人 × 2 格先出预览、取消不写、确认后写入；撤销回到原值（同样经服务层）；已封账月份双击不进入编辑；真实窗口截图。
- **风险与注意**：撤销是界面再提交一次"改回原值"（3.7）；组件事件的订阅回调要等当前界面事务结束才触发，测试里"触发"和"断言"分成两次窗口操作（`AGENTS.md` 第 10 节）。

#### WP24 界面：封账确认与发放日期更正

- **做完的样子**：点"封账"弹红色确认框，列出本月和上个月并排的人数、应发合计、代扣合计、实发合计，变化大的标黄（`CloseCheck`，二期方案第 4 章功能清单），写明"封账后不能修改"；该做的事没做完时封账被拦住并逐条说明原因；封账后页面变只读、页头写明；已封账的月份可以"更正实际发放日期"，确认框说明税款所属期变不变；"复算核对"显示几人一致、几人不一致。
- **量级** 中　**依赖** WP21、WP17、WP23　**可并行** WP27～WP36（依赖里的 WP23 是接力链的前一环——修订版，评审意见 2）
- **文件**：新增 `src/pages/pay/payroll/close_dialogs.rs`；接力修改 `payroll.rs`、`payroll/view.rs`；新增 `tests/pay_closing_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_closing_ui`——确认框里本月、上个月的人数和合计与 `CloseCheck` 一致，"变化大"的标记和服务层给的一样（修订版改）；说明里的阈值文字就是 `CloseCheck.change_threshold`（界面不从 `pay_rules()` 里自己推；第 3 轮修订）；有拦住的原因时确认之后不封账、原因逐条显示（第 ⑦ ⑧ 条成立时，按 `CloseCheck.must_close_first` 画"去封 ×× 月"的按钮直接切过去——界面分册 5.6 已经做了，第 3 轮把"做不做由界面分册定"改成"做"）；上个月还在编辑中时并排的两栏照常显示、旁边写一句"上个月还没封账，数字还会变"（`MonthTotals.status`）；封账成功后只读、页头有字；更正发放日期后税款所属期跟着变、有日志；复算结果显示一致。
- **风险与注意**：不可逆操作的确认键是实心红（`AGENTS.md` 第 11 节）；确认框里**不出现**"解除封账"。

#### WP25 界面：税额核对面板

- **做完的样子**：编辑中的月份里有一小块"税额核对"：手工录入或从文件导入扣缴端算出的本期税额；逐人列出系统数、扣缴端数、差额；有差异的提示"先补录扣除等输入、重算"；"按扣缴端的数改 R"要确认，改过的格角上有记号；显示"还有 N 处差异没处理"。同一税款所属期有几份工资表时说明数录在后一笔上。
- **量级** 中　**依赖** WP21、WP16、WP19、WP24　**可并行** WP27～WP36（依赖里的 WP24 是接力链的前一环——修订版，评审意见 2）
- **文件**：新增 `src/pages/pay/tax_check.rs`；接力修改 `payroll.rs`、`payroll/view.rs`；新增 `tests/pay_tax_check_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_tax_check_ui`——录入后三项都显示；差额不为零的行有提示；"按扣缴端的数改 R"确认后 R 变、有记号、有日志；没处理的差异数归零。
- **风险与注意**：面板是工资表页里的一小块，版面由界面分册定；金额右对齐、千分位、两位小数。

#### WP26 界面：一次性发放与补差对话框

- **做完的样子**：对话框里可以一次选多个人、填金额、选计税方式（一次给多人登记同样的一笔，`save_adjustments`，整批一个事务——修订版，界面分册 8.1 第 25 条）；补扣填正数、界面取负再交服务层（1.5 第 11 条）；做补发、补扣时填原因和原月份；选"不计税"时要从四个名目里选一个；种类多一个"税款差额"（关联已封账的原月份，补充口径 C；界面分册 5.3 要加这个选项）；这个月已登记的补差能列出来、能作废（要原因）。
- **量级** 中　**依赖** WP21、WP15、WP25　**可并行** WP27～WP36（依赖里的 WP25 是接力链的前一环——修订版，评审意见 2）
- **文件**：新增 `src/pages/pay/adjustment.rs`；接力修改 `payroll.rs`、`payroll/view.rs`；另修改 `src/support.rs`（加多选字段 `pick_many_field`，`support.rs` 接力的第三环——修订版）；新增 `tests/pay_adjustment_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_adjustment_ui`——一次选 3 人登记、其中一人被服务层拒绝时整批不写、那个人被标出来（修订版加）；补扣的金额交给服务层时是负数（修订版加）；必填项缺失就地提示；不计税不选名目不能保存；登记后表格里这个人的 R 或 V 跟着变；作废要原因、有日志。
- **风险与注意**：对话框里的表单要限高滚动（`support::form_dialog`，`AGENTS.md` 第 10 节）。

#### WP27 界面：薪酬标准页面

- **做完的样子**：列表按人显示现行的发法、金额和生效月份；点开看历史几段；右上"新增""批量导入"；新增的对话框填发法、金额、自某月起，确认里写明"旧的一段自动截止到 ×× 月"；改动留痕；日期段落在已封账月份时显示那句提示；从员工详情跳过来（`Go::SalaryStandard(某人)`）时选中并打开那个人（`pick`，WP20 留的入口——修订版）。
- **量级** 中　**依赖** WP20、WP12　**可并行** WP21～WP26、WP29～WP36、WP38
- **文件**：新增 `src/pages/pay/standards.rs`、`standards/view.rs`；新增 `tests/pay_standards_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_standards_ui`——新增一段后列表和详情更新、旧的一段截止；`Go::SalaryStandard(某人)` 过来时选中了那个人（修订版加）；重叠的日期红框说明；作废要原因；表格有高度；截图。
- **风险与注意**：选人用一期的做法（按姓名、工号搜）；金额输入沿用 `FormReader::cents`（`crates/hr-ui/src/support.rs:727`）。

#### WP28 界面：薪酬标准批量导入向导

- **做完的样子**：选文件 → 预览（新增几条、修改几条、有问题的几条，能只看有问题的行）→ 确认（写明先自动备份）→ 写入 → 可以去操作日志看记录。
- **量级** 中　**依赖** WP27、WP18　**可并行** WP21～WP26、WP29～WP36、WP38
- **文件**：新增 `src/pages/pay/standards_import.rs`；新增 `tests/pay_standards_import_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_standards_import_ui`——走完各步、有错误时进不了确认、确认后列表更新；预览表有高度。
- **风险与注意**：沿用一期导入向导的做法（步骤条 `Stepper`、`AGENTS.md` 第 10 节）；"选文件"用 `support::pick_files`（按钮文字的事，`AGENTS.md` 第 10 节）；界面测试要的文件由服务层的 `write_standards_workbook`（WP18 提供）写——`hr-ui` 自己没有能写 Excel 的依赖（修订版）。

#### WP29 界面：个税资料页面

- **做完的样子**：左边选人，右边是这个人的扣除记录（种类、每月金额、起止月份），能增、改、作废；超过参考标准给橙色提醒；"导入"走预览；"期初累计数"是一个小向导（选年度、逐人录入、保存；默认值来自 `tax_opening_drafts`，保存后显示 `TaxOpeningReport` 里的提醒；文件导入第 1 步不做——修订版）；日期段落在已封账的税款所属期时显示那句提示、不拦。
- **量级** 中　**依赖** WP20、WP13、WP19　**可并行** WP21～WP28、WP30～WP36、WP38
- **文件**：新增 `src/pages/pay/tax_data.rs`；新增 `tests/pay_tax_data_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_tax_data_ui`——增改作废；重叠的时段红框说明；期初累计数向导走完后人人有数、提醒显示出来；表格有高度；截图。
- **风险与注意**：起止月份是**税款所属期**，界面上的文字必须写明（二期方案 5.6 的例子：员工 6 月才报 3 月起的扣除，起始月填 3 月）。

#### WP30 界面：工资规则页面

- **做完的样子**：列出工资规则和个税参数的每个键：现在生效的值、历史各版本；改的时候写"自哪个月起"，并标明这一类按工资月份还是按税款所属期取值；保存前校验、就地提示；某一项还没有值时显示"按现行工资表填入"或"按现行政策填入"的按钮，填入后仍要核对才能保存。
- **量级** 中　**依赖** WP20、WP14　**可并行** WP21～WP29、WP33～WP36、WP38
- **文件**：新增 `src/pages/pay/rules.rs`、`rules/view.rs`——接力链的起点。
- **验收**：`cargo test -p hr-ui --test pay_rules_ui`——保存一个值后列表更新、有日志；非法值红框说明；"填入"按钮填的是参考值、不点保存不写库。
- **风险与注意**：比例的输入框显示成百分数还是小数由界面分册定，存进库的一律是小数文本（3.1.2）；结构化的两项（预扣率表、扣除标准）点开是 WP31 的编辑器。

#### WP31 界面：税率表与扣除标准的结构化编辑器

- **做完的样子**：预扣率表按行编辑（上限、预扣率、速算扣除数），能加行、减行，带"按现行政策填入"；专项附加扣除参考标准同样；都带生效月份（税款所属期）；保存前校验（上限从小到大、最后一级没有上限）；行和值文本的编解码用领域层的 `pay_rule::parse_*` / `format_*`，界面不自己拼 JSON（修订版，界面分册 8.1 第 3 条）。
- **量级** 中　**依赖** WP30、WP14　**可并行** WP21～WP29、WP33～WP36、WP38
- **文件**：新增 `src/pages/pay/tax_table.rs`；接力修改 `rules.rs`、`rules/view.rs`（加入口）；新增 `tests/pay_tax_table_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_tax_table_ui`——"按现行政策填入"后每行的值等于参考值；减掉最后一级不能保存；保存后 `tax_check`、计算用的是新表。
- **风险与注意**：照系统参数页里退休年龄表编辑器的做法（`crates/hr-ui/src/pages/parameters/structured.rs`；它是 `pub(super)`，只对 `parameters` 模块可见，复用要先抽出来）；"长列表的'添加'按钮放顶上"（`AGENTS.md` 第 10 节）。

#### WP32 界面：工资项目维护

- **做完的样子**："工资规则"页里有一块"工资项目"：列出全部项目和属性，能改名、调顺序、停用（带公式的不能停用）、改四个属性和取整方式；带公式的项目里不能改的部分灰掉；错误就地提示。
- **量级** 中　**依赖** WP30、WP14、WP31　**可并行** WP21～WP29、WP33～WP36、WP38（依赖里的 WP31 是接力链的前一环——修订版，评审意见 2）
- **文件**：新增 `src/pages/pay/items.rs`；接力修改 `rules.rs`、`rules/view.rs`（加入口）；新增 `tests/pay_items_ui.rs`。
- **验收**：`cargo test -p hr-ui --test pay_items_ui`——改名后工资表的列名跟着变；停用带公式的项目被拒并说明；两个项目抢同一个公式被拒；把一个发放项改成"不计入应发、与计税无关"时给一句提示"这一项照发不计税"（不拦保存；3.4 的说明，第 3 轮修订）；表格有高度；截图。

#### WP33 一期改动：内退生活费改由薪酬标准来（领域与服务）【条件包】

> **2026-12-26 已做完**：使用者当晚答复问题 13 的另一半"内退由公司发"（按"内退生活费由本单位发、进系统工资表"理解，理解对不对等使用者核对）。验收各项都通过（`tests/pay_early_retirement.rs` 6 条；`tests/service.rs` 里内退信息表两个金额的断言照旧）；结果和与本包设计的出入记在 `docs/phase2-dev/acceptance.md` 第 12 节、`docs/phase2-dev/service.md` 5.4 节。

只在问题 13 答复"内退由系统发"时做；答复"照旧在系统外发"时跳过本包和 WP34，改做 WP35（把内退的工资口径设成"不进工资表"）。

- **做完的样子**：办内退时，系统用内退信息表的税前数自动生成一条"固定月金额"的薪酬标准（生效月份是内退开始日期所在的月）；之后生活费调整只改薪酬标准；内退名册的"税前金额"读现行薪酬标准、"税后金额"读最近一期已封账工资表算出来的实发（没有工资表时留空）；导入内退名册时两个金额列照样写进内退信息表并生成薪酬标准；撤销内退变动时一并作废自动生成的那条薪酬标准。另外顺手把 `crates/hr-app/src/rosters.rs` 里导出要用的私有项改成 `pub(crate)`（只改可见性，给 WP37 用——修订版，评审意见 3）。
- **量级** 中　**依赖** WP11、WP12　**可并行** WP20～WP32、WP35、WP36、WP38（文件不重叠；但做完要重跑一期的界面测试）
- **文件**：修改 `crates/hr-domain/src/roster.rs`、`crates/hr-app/src/status.rs`、`src/records.rs`、`src/rosters.rs`、`src/import/normalize.rs`、`src/import/validate.rs`、`src/import/write.rs`；新增 `tests/pay_early_retirement.rs`。
- **验收**：`cargo test -p hr-domain`、`cargo test -p hr-app`——内退名册的两个金额来自外面传进来的数（薪酬标准、最近工资表），不再读内退信息表（`crates/hr-domain/src/roster.rs:702`、`:733-737` 现在是读内退信息表的）；办内退自动生成薪酬标准（来源 `early_retirement`）；`undo_change` 撤销内退时作废它（`crates/hr-app/src/status.rs:576-584` 现在只作废内退记录）；导入内退名册后薪酬标准存在；`crates/hr-app/tests/service.rs:1899-1900` 照旧通过（内退信息表上的两个金额是"办内退时的标准"，不变）。
- **风险与注意**：这改的是一期口径第 12 项"第一版只记录"（`docs/phase1-design.md:724`），所以必须等答复；内退信息表的两个金额列在数据上不变，只是不再参与计算。

#### WP34 一期改动：内退生活费（界面）【条件包】

> **2026-12-26 已做完**（随 WP33）：`tests/pay_early_retirement_ui.rs` 3 条，`people_pages` 里办内退的用例跟着改了并通过；真实窗口核对后改了两处（标签长度和标签栏宽度、没填时的预览文字），截图 `docs/screenshots/phase2-early-retirement-*-light.png` 三张。

- **做完的样子**：员工详情"内退"一栏的两个金额显示成"办内退时的标准"（只读），旁边显示"现行生活费（薪酬标准）"和"最近一期实发"；内退记录的表单里两个金额不能再改；办内退的表单只填税前生活费（税后不再填），并说明"发的时候由系统按月计算"。"去修改…"用 WP20 加好的 `Go::SalaryStandard`，本包不碰 `support.rs`、`shell.rs`（修订版）。
- **量级** 中　**依赖** WP33　**可并行** WP21～WP32、WP35、WP36、WP38
- **文件**：修改 `crates/hr-ui/src/pages/employees/records.rs`、`src/pages/employees/panes.rs`、`crates/hr-ui/src/pages/status_change/form.rs`；新增 `tests/pay_early_retirement_ui.rs`。
- **验收**：`cargo test -p hr-ui --test people_pages --test pay_early_retirement_ui`；截图。
- **风险与注意**：现在填两个金额的地方在 `crates/hr-ui/src/pages/status_change/form.rs:107-108`、`:443-452`、`:762-774`，内退记录表单在 `crates/hr-ui/src/pages/employees/records.rs:230-231`、`:745-753`、`:975-1001`，详情在 `panes.rs:554-560`；`tests/people_pages.rs` 里办内退的测试（`:140`、`:270`、`:354`、`:481`）要跟着改。

#### WP35 一期改动：在岗状态的"工资口径"属性编辑

- **做完的样子**：数据字典页编辑「在岗状态」的取值时多一块"工资口径"（年薪制 / 固定月金额 / 不进工资表）；保存后新建月份取名单按它来；改它记日志（字典维护）。
- **量级** 小　**依赖** WP1　**可并行** 任何不碰 `dictionary.rs` 的包（结构化清单里展开为除 WP1、WP41、WP42 之外的全部包，见 4.1 第 2 条）
- **文件**：修改 `crates/hr-ui/src/pages/dictionary.rs`（可以加 `src/pages/dictionary/pay_attr.rs`）；新增 `tests/pay_status_attr_ui.rs`。
- **验收**：`cargo test -p hr-ui --test shell --test pay_status_attr_ui`——改内退的工资口径为"不进工资表"后，`default_policy` 不再生效、新建月份的名单里没有内退的人；原有字典页的测试照旧。
- **风险与注意**：现在字典页新增取值时属性是空的（`crates/hr-ui/src/pages/dictionary.rs:279`），修改时沿用原来的属性（`:266-271`），服务层原样保存（`crates/hr-app/src/catalog.rs:361-370`）——本包只动界面。

#### WP36 一期改动：掩码规则加银行卡号

- **做完的样子**：掩码规则多一项"银行卡号保留后几位"（默认 4），系统参数页的掩码规则对话框里能改；领域层有 `mask_card`；老库里存的掩码规则没有这一项时按默认值。
- **量级** 小　**依赖** 无　**可并行** 任何不碰这三个文件的包（结构化清单里展开为除 WP41、WP42 之外的全部包，见 4.1 第 2 条）
- **文件**：修改 `crates/hr-domain/src/mask.rs`、`src/params.rs`、`crates/hr-ui/src/pages/parameters/structured.rs`；新增 `tests/pay_mask_ui.rs`。
- **验收**：`cargo test -p hr-domain`、`cargo test -p hr-ui --test retirement --test system_pages --test pay_mask_ui`。
- **风险与注意**：`MaskRules` 带 `deny_unknown_fields`（`crates/hr-domain/src/mask.rs:8`），新字段要 `#[serde(default)]`；`MASK_RULES_JSON`（`crates/hr-domain/src/params.rs:229`）同步加上，"默认 JSON 与默认值一致"的测试才成立；`params.rs:453-467` 的结构体字面量要多写一个字段；`params.rs:232-233` 的提示文字里的示例也要更新。第 1 步没有银行卡数据，本包只是把规则和编辑项先做好（第 3 步用）。

#### WP37 导出工资表（两张表）

- **做完的样子**：导出的工作簿第一张表是在岗人员的工资表：表头在第 1 行（现行表没有标题行）、23 列的顺序和表头与现行表一致、大病医疗并入医疗那一列（表头用 `export_header`，空着用项目的名称——修订版）、金额是数值单元格（千分位、两位小数）、序号自动生成；第二张表是"内退（待岗）人员发放表"（工号、姓名、部门、生活费、各项代扣、个税、实发），没有这类人时不出第二张；身份证号默认掩码，导出完整值要单独勾选、二次确认；记日志。
- **量级** 中　**依赖** WP4、WP11、WP14　**可并行** WP15～WP20、WP22、WP35、WP36
- **文件**：填写 `crates/hr-app/src/pay/export.rs`；新增 `tests/pay_export.rs`；WP33 跳过时另外只改 `crates/hr-app/src/rosters.rs` 的可见性（2.8；WP33 做了就不碰它——修订版，评审意见 3）。
- **验收**：`cargo test -p hr-app --test pay_export`——写出后用 `calamine` 读回：表头文字和顺序、每一格的数值和 `payroll(month)` 一致、大病合并、不计发的人不在、身份证号是掩码；没有固定月金额的人时只有一张表；日志；建议文件名（`export_file_names`）形如"公司简称工资表YYYYMM"（修订版加）。
- **风险与注意**：表头文字没有和现行表逐字核对（1.6 第 1 条），对账时由使用者确认；只写"计发"的人；写 Excel 的样式沿用 `crates/hr-app/src/rosters.rs:260-287`。

#### WP38 导出工资条（含页面上的入口）

- **做完的样子**：工资表页多一个"工资条…"按钮；选月份后导出一人一段的 Excel 工资条；版式等使用者看过样子再调；记日志。
- **量级** 小　**依赖** WP11、WP26　**可并行** WP27～WP36（接力链的最后一环）
- **文件**：填写 `crates/hr-app/src/pay/slips.rs`；接力修改 `crates/hr-ui/src/pages/pay/payroll.rs`、`payroll/view.rs`（加按钮）；新增 `tests/pay_slips.rs`。
- **验收**：`cargo test -p hr-app --test pay_slips`——人数与工资表一致，每人的金额和 `payroll(month)` 逐项一致；`cargo test -p hr-ui --test pay_payroll` 仍通过。
- **风险与注意**：二期方案说来不及就挪到第 3 步；本包可以整体后移而不影响别的包。

#### WP39 演示数据

- **做完的样子**：`cargo run -p hr-app --example sample_db -- <数据目录> --top-up` 给已有的演示库补上编造的工资数据：每个示例员工一条薪酬标准（在岗的年薪制、内退的固定月金额）、部分人的扣除记录、一年的期初累计数（按演示的启用月）、工资规则和个税参数的参考值（演示用）、两个月的工资表（前一个月已封账、带快照；后一个月编辑中，里面有一处实发为负、一处不计发、一笔补发、一处按扣缴端的数改过的 R）。**月份从 `at` 推出**：已封账的是 `at` 所在月的上一个月，编辑中的是 `at` 所在月（交付分册 3.1 的结论；修订版写死）。**做法走和服务层一模一样的路径**（修订版定，评审意见 6）：`sample.rs` 里加私有函数 `pay_demo_in(tx, at, by, only_missing)`，在 `fill` 的事务里按顺序调各用例的 `_in` 主体（新建月份 → 录手工项 → 计算 → 录扣缴端税额 → 封账 → …，存储与服务分册 3.1、6.2），所以快照是真正的封账代码写出来的、每一步各有日志、计算时间和日志时间都取传进来的 `at`；`service.rs` 不用改，`tests/service.rs` 里"第二次补缺不再记日志"的断言照样成立。补缺是幂等的（两个演示月份都在就什么都不补），已有的不动；新建示例库时顺手给两位内退的示例员工填上内退记录的税前数，补缺时不改已有的内退记录（交付分册问题 7）。数值以交付分册 3.4～3.8 为准（分册索引）。
- **量级** 中　**依赖** WP4、WP10、WP11、WP12、WP13、WP14、WP15、WP17　**可并行** WP40
- **文件**：修改 `crates/hr-app/src/sample.rs`、`examples/sample_db.rs`；新增 `tests/pay_sample.rs`；可另新增 `crates/hr-app/src/sample/pay.rs`（在 `sample.rs` 里 `mod pay;`，把工资示例拆出去——`sample.rs` 已经 1,900 多行，`AGENTS.md` 第 10 节要求长文件分模块写；修订版，交付分册问题 6）。
- **验收**：`cargo test -p hr-app`——示例库上两个月的工资表能算、前一个月复算一致；在临时目录上跑 `--top-up` 两次，第二次什么都不补、操作日志不增加；演示库的 `calculated_at`、`closed_at` 和日志时间是 `at`（自动测试里就是 `with_sample` 的固定时间戳），不是"现在"（修订版加）。
- **风险与注意**：**不要碰 `target/release/演示版` 本身**——演示库里有使用者的测试痕迹，补缺由使用者自己运行命令（`AGENTS.md` 第 10 节"给已有的示例库加人用补缺，不要重建"）；所有界面测试都用示例库（`crates/hr-ui/tests/common/mod.rs:21-36`），示例数据一变全部界面测试都要重跑；示例的月份跟着 `at` 走（修订版）：`with_sample` 用固定时间戳（`crates/hr-app/src/service.rs:436`），所以自动测试里是固定月份，这一行不要改（交付分册问题 12）；界面测试不要再自己新建"今天所在的月份"，用示例库里现成的编辑中那个月（"新建月份只能建在最后一个月之后"）；金额全部编造，不出现像真的证件号、手机号、银行卡号。

#### WP40 历史对账工具

- **做完的样子**（修订版，评审意见 8；第 3 轮带上税款所属期）：`cargo run -p hr-app --example reconcile -- <输出目录> <历史工资表>=<工资月份>[:<税款所属期>] …`——一次运行按月份顺序吃**多份**历史工资表，在同一个临时库里先建第 1 个月、封账，再建第 2 个月，个税的累计才带得过去（原来的写法每个月一个新建的临时库，第二个月的 R 只能报"个税断链"）；临时库建在输出目录下，不碰真实数据。工资月份后面可以用 `:` 写上当时的税款所属期（提前发、补发、扣缴端归期特殊时），不写按参数确认表里的发薪规则经 `next_period_defaults` 带出、作为 `create_period` 的第三个参数传进去；报告首页逐月写明是"按规则带出"还是"命令行给的"；计划发放日期只是临时库里的一个日期，规则里没有发薪日时用工资月份下一个月的 1 日，不进任何比较；给的税款所属期比前一个工资月份的还早时报错停下（交付分册 5.2.2 的两处技术做法，8.8 知悉）。现行表没有工号（二期方案 2.2），所以另有三个**可选**输入：① 扣除与期初数的表（扣除记录、启用之前各期的期初累计数——R 列要靠它们）；② 姓名–工号对照表（一期的在职名册导出就行；任何带"工号""姓名"两列的工作表）；③ 扣缴申报表（有它时 R 列改和"应预扣预缴税额"比）。认人：给了 ② 时各份文件按工号认人，没给 ② 时都按姓名认人、① 的工号列不看；任何一份文件里有重名而没有 ② 报错停下；没给 ② 时 ① 里对不上人的行列进"没对上的人"。每个月：按文件录入同样的年度薪酬和手工项，算一遍，逐人逐项比较 F～V，输出一份 Excel 报告（每处差异：人、列、历史值、系统值、差额、可能的原因分类——取整 / 驻村补贴没加进应发 / 个税断链 / 其他）。认不出人时报错停下；拿不到 ① 时 R 列只能报"个税断链"，报告的首页写明缺了哪些输入。
- **量级** 中　**依赖** WP10、WP11、WP19　**可并行** WP39
- **文件**：新增 `crates/hr-app/examples/reconcile.rs`；新增 `tests/pay_reconcile.rs`（用编造的两行样例文件走一遍流程）。
- **验收**：`cargo test -p hr-app --test pay_reconcile`——用编造的样例走一遍：单个月份的 F～Q、S～V 逐人一致；**连续两个月、第二个月的 R 和历史一致**的样例（带了扣除与期初数，修订版加）；缺 ① 时 R 列报"个税断链"、其余列照常比；重名又没有对照表时报错停下；**同一个月份给两份、月份不连续（中间缺月）时报错停下并说明缺哪几个月**（个税是累计的，缺一个月后面都对不上；第 2 轮修订，交付分册 5.2.2——第 3 轮改正节号，原来写成 5.2.3）；命令行给了税款所属期时 `create_period` 用给的那个、没给时和 `next_period_defaults` 带出的一致，给的税款所属期比前一个工资月份的还早时报错停下；没给对照表时 ① 按姓名认人、对不上人的行列进"没对上的人"，有对照表时按工号认人、工号对不上的行报错停下（第 3 轮修订，交付分册 5.2.2）；example 能编译。真实的对账由使用者拿脱敏副本在仓库外执行，结果不进代码库（红线 1）。
- **风险与注意**：通过标准待问题 27 确认（1.4）；本工具把"逐人逐项（含 R 列）"和"除 R 列外"两种比对都输出，两种口径都能判；拿不到扣除与期初数时 R 列对不了，这是这一步的已知限制，验收记录里如实写明（修订版）；命令行的具体写法由交付分册定。

#### WP41 端到端验收与表格高度回归

- **做完的样子**：二期方案第 8 章的"封账演练"整条走通，做成自动测试（服务层一条、界面一条）；`table_heights.rs` 覆盖四个新页面里所有有表格的；仓库里没有"施工中"的空壳。
- **量级** 中　**依赖** WP16、WP17、WP19、WP21、WP23、WP24、WP25、WP26、WP27、WP28、WP29、WP30、WP31、WP32、WP37、WP38、WP39
- **文件**：新增 `crates/hr-app/tests/payroll_flow.rs`、`crates/hr-ui/tests/pay_flow.rs`；修改 `crates/hr-ui/tests/table_heights.rs`。
- **验收**：`cargo test -p hr-app --test payroll_flow`、`cargo test -p hr-ui --test pay_flow --test table_heights`；`grep -rn "施工中" crates/` 没有输出。封账演练照二期方案第 8 章的每一步：录入扣缴端算出的税额 → 有差异的行先补录扣除、重算，仍有差异的按扣缴端的数改 R → 封账 → 改这个月份的工资表被拦住并说明原因 → 把一条扣除记录的起始月填进已封账的税款所属期，出现提示、不拦，编辑中月份的个税按累计数变少 → 在下个月做一笔不计税的补发（退还多扣税款——记成"税款差额"，以后各月的累计跟着扣缴端走，补充口径 C；修订版）和一笔退票重发，累计收入不变 → 实发为负的行被标红、不处理就不能封账 → 用快照复算，结果一致。
- **风险与注意**：示例数据多了几类人之后，行数和行号别写死，按姓名找行（`AGENTS.md` 第 10 节）；`table_heights.rs` 的 `rows_of` 加四个页面的分支（`crates/hr-ui/tests/table_heights.rs:26-40`）；依赖里补上了 WP28、WP31、WP32（表格高度要覆盖薪酬标准导入向导和工资规则页的两块）、WP38（工资条按钮）、WP16、WP19（封账演练要走到税额核对的导入）——修订版，评审意见 10。

#### WP42 文档与截图

- **做完的样子**：`docs/phase2-dev/acceptance.md` 汇总第 1 步的验收记录：测试结论（通过数 / 失败数 / 未验证项）、各页面真实窗口截图的索引、截图发现的问题和处理、已知限制、给使用者的人工试跑建议、改动清单；`AGENTS.md` 第 0 节的进度和第 10 节新增的踩坑更新；`docs/phase1-design.md` 末尾新开一节，写二期的衔接和被二期改了口径的旧句（只新开、不改旧文，交付分册 4.4；修订版）。`AGENTS.md` 第 3 节不用改——小验证并进了 `spikes/p0-validation`（意见 11）。
- **量级** 中　**依赖** 全部（至少 WP41）
- **文件**：新增 `docs/phase2-dev/acceptance.md`；修改 `AGENTS.md`（只第 0 节、第 10 节）、`docs/phase1-design.md`（只新开一节；修订版）。
- **验收**：三条全局命令通过；文档里每一条结论都有对应的命令输出或截图，没有"应该没问题"；`git status` 里只有本步该有的文件（截图只能用编造的示例数据）。

### 4.4 关键路径与并行安排

```text
领域主线（严格依次）：
  WP1 → WP3 → WP5 → WP6 → WP7 → WP8 → WP9 → WP10 → WP11 → WP16 → WP17
WP2（迁移）在 WP1 之后，和 WP3、WP5 同时做；WP4 在 WP2 之后，和 WP3、WP5 同时做
WP12、WP13、WP14 在 WP9 之后，和 WP10、WP11 同时做
WP15 在 WP11 之后；WP18 在 WP12 之后；WP19 在 WP11、WP13、WP16 之后；WP37 在 WP11、WP14 之后

界面主线（严格依次）：
  WP0 → WP22（可编辑表格）
  WP20 → WP21（要等 WP22、WP37）→ WP23 → WP24 → WP25 → WP26 → WP38（依次接力同一个页面文件）
WP27、WP29、WP30 在 WP20 之后各自独立；WP28 在 WP27 之后；WP31、WP32 在 WP30 之后依次接力
一期的 support.rs 也是接力：WP20 → WP21 → WP26（先后和上面那条工资表页面的链一致；修订版）
接力链上后一个包的依赖里都写了前一个（WP23 → WP24 → WP25 → WP26 → WP38，WP31 → WP32）

收尾：WP33 → WP34（按答复）；WP35、WP36 随时；WP39 → WP40 → WP41 → WP42
```

两条主线可以同时推进：领域主线（WP1 到 WP11）和"WP0 → WP22"这条界面线互不依赖，在 WP21 处汇合（它要等 WP11 和 WP22）。

## 五、给代码评审的清单

每个包评审时先过"每个包都要看的"，再看各自的重点。评审的结论写进该包的交付说明。

### 5.1 每个包都要看的

1. **金额与比例**：没有用 `f32` / `f64` 表示或计算金额、比例（红线 6）；`grep -n 'f32\|f64'` 的命中只允许是列宽、像素、行高这类地方。每个公式只在最后一步取整一次；四舍五入是"五也进位"（远离零）；`Decimal` 做过除法之后不再乘一个先取过整的数。
2. **月份**：凡是取参数、取薪酬标准、取扣除记录、算累计的地方，先问一句"这里该用工资月份还是税款所属期"；测试里有跨年的那一个月（12 月工资次年 1 月发放）和同一税款所属期两笔的情形。
3. **封账拦截**：每个针对某个工资月份的写用例（3.6 列了清单）在事务里第一件事调了 `ensure_editable`；没有任何"解除封账"的入口、按钮、服务方法；004 的触发器在，并且有测试证明它拦得住。
4. **日志**：每个写用例都记了日志；摘要里没有金额；操作类型、对象种类用的是 3.8 的编码；作废类的操作带原因。
5. **分层**：界面层没有公式（`hr-ui` 里不出现比例、税率的算式）；`hr-domain` 没有读时钟、查库；`hr-storage` 没有业务校验；依赖方向没有反向的。
6. **`AGENTS.md` 第 10 节已经踩过的坑**（界面包逐条对照）：元素编号显式；带编号的元素紧接 `.test_support()`；放表格的卡片 `.flex_1().min_h_0()`、表格容器外不再套块容器；滚动容器里的子元素禁止收缩、要占满高度的表格不包；滚动条显式要；放横向容器里的长文字 `.flex_1().min_w_0()`；标签不放进窄列；程序填值不发事件；出错说明用 `widgets::problem_line` 带编号；出错的输入框拿到光标时保持红框；表单比窗口高时限高滚动；`prompt_for_paths` 不自己填 `prompt`；长文件写完立即编译。
7. **编码规范**（`AGENTS.md` 第 3 节）：注释是中文、解释"为什么"；每个模块顶部有一句用途说明；公共类型和方法有文档注释；可能因用户输入失败的地方没有 `unwrap()`；错误文字说清"哪一项、为什么、怎么改"；没有魔法数字和裸字符串（项目编码、状态编码走常量）。
8. **数据**：测试和示例数据全部编造，没有像真的证件号、手机号、银行卡号；没有打开 `data/` 或 `target/release/演示版`；测试用 `HR_SYS_DATA_DIR` 或临时目录。
9. **测试**：缺依赖时显式失败，不悄悄跳过；二期方案第 8 章点名的边界用例在对应的包里都有；有表格的页面有自己的表格高度检查；新版面有真实窗口截图。
10. **交付说明**：附改动清单（新增 / 修改 / 删除）和测试结论（通过数 / 失败数 / 未验证项）。

### 5.2 各包的重点

| 包 | 评审重点 |
|---|---|
| WP0 | 结论是不是来自真实窗口和真实运行；第 0 期已经验证过的有没有被重做；A、B 两种做法的限制写清楚没有；截图只用投递的消息、没动使用者的指针和剪贴板 |
| WP1 | 类型和 3.1、3.2 逐字段对；`ItemAttrs.pay` 对旧 JSON 的兼容有测试；三处完整的 `ItemAttrs` 字面量都补了 `pay: None`，`cargo clippy --workspace` 通过（修订版加）；`PayMonth`、`TaxPeriod` 没有混用；编码常量和 3.8 一致 |
| WP2 | 迁移只追加、不改旧表的数据；唯一约束都带 `WHERE voided = 0`；外键开着的条件下引用不存在的记录被拒；触发器拦的是"所属月份"（已封账和已作废都拦），补差的原月份不受影响，`closed` 改不回别的状态（修订版加）；合并「不计发原因」只改编辑中月份的行（修订版加）；003 的测试改成 `[3, 4]` 而不是删掉断言 |
| WP3 | `effective` 的"不晚于"和"作废的跳过"；跨年的那两组单元测试；比例的小数位和上限；取整对负数的约定和测试一致 |
| WP4 | 预置项目与 3.4 逐行对（编码、公式槽、四个属性、取整、导出列）；补齐不覆盖已有的；字典数量断言是改成 23 而不是删掉 |
| WP5 | 税率档分界点；本期税不为负；同一期两笔的合并（减除费用一次、专项扣除按合计）；跨年重新起算；期初累计数只加一次 |
| WP6 | 每个公式只在最后取整一次；折算系数的分子分母；工会经费的两步取整和基数的选择；薪酬标准两段无缝衔接 |
| WP7 | 11 步的先后；J、Q、S、V 的组成和属性一致（"其他单位代缴"两项进 Q 不进累计专项扣除）；一次性发放和补差默认不进 J，勾了"计入应发"的只进一次；`overrides` 采用之后 S、T、U、V 跟着变；整月的检查和一个人的问题分开；算不出来的人不影响别人；同输入同输出（中间几处是修订版加的） |
| WP8 | 快照自包含（复算不查库）；样例是编造的；格式版本认不出时报错；差异报告有三项 |
| WP9 | `history` 的装配：期初累计数 + 本期之前各已封账月份，不多加不少加；其他扣除按扣除记录的起止月份算"应扣"、已预扣税额扣掉税款差额、`overrides` 取改过的格（修订版加）；同一期两笔的 `sibling`、`already_withheld_cents`、`claims_month`；在职起止日（离开当天不算在职，同一期 `employed_on` 的口径，`crates/hr-domain/src/employment.rs:61-64`）；`ensure_editable` 的提示文字固定 |
| WP10 | 名单规则和默认口径问题 13 一致；关掉计发不改档案状态；重新取名单不删除；已封账月份的重取被拒；老库的默认口径兜底 |
| WP11 | 预览和写入同一段校验；有错整批不写；公式格、已封账月份改不了；`override` 在重算后保留；`needs_recalc` 的干跑比较不含 `override` 的格 |
| WP12、WP13 | 区间重叠的检查；新旧衔接只处理"接在后面"这一种；追溯提示不拦；日志不写金额 |
| WP14 | 非法值的文字来自领域层；同键同月份是覆盖；作废一版后的取值；项目属性的修改限制（带公式的） |
| WP15 | 补发补扣的原月份和原因必填；不计税必选名目；只能挂编辑中的月份；并入的进 R 不进 J、不计税的进 V 不进 R；`save_adjustments` 整批一个事务；税款差额关联的是已封账的月份、符号和名目对得上（修订版加） |
| WP16 | 差额 = 扣缴端数 − 生效的 R；同期多笔录在后一笔、比的是之和；`apply_agent_tax` 留下 `system_cents` 和 `origin = override`、有日志 |
| WP17 | `close_check` 的每一种拦住的原因各有测试（含封账先后的两条）；封账的顺序（写结果 → 写快照 → 改状态）；`planned_pay_date` 写成封账时填的日期；本月和上个月的合计、"变化大"的标记都来自服务层（修订版加）；快照含不计发的人；`correct_pay_date` 不改金额；复算一致 |
| WP18、WP19 | 有错整批不写；先备份；原始值留痕；`.xls` 的读法；按工号认人 |
| WP20 | 一级导航仍是六组、顺序不变；四个新页面的编号唯一；空壳在 WP41 之前全部被替换；`go` 里的新分支照 `Go::StatusChange` 的写法（修订版加） |
| WP21～WP26 | 3.7 的列：只读列进不了编辑、R 格只能经"税额核对"改；粘贴先预览；确认框里没有"解除封账"；不可逆操作的确认键是实心红、列出影响范围；出错就地提示不弹窗；有没保存的修改时离开要提示；每类新版面有截图 |
| WP27～WP32 | 日期段落在已封账月份时显示提示、不拦；起止月份的文字写明是税款所属期；"填入"按钮填的只是参考值、不点保存不写库；结构化编辑器的校验 |
| WP33、WP34 | 条件包的答复在不在；内退信息表的数据不变；自动生成的薪酬标准能被撤销；一期的测试是跟着改而不是删掉 |
| WP35 | 只动界面；老库的默认口径在没改属性时照旧 |
| WP36 | `deny_unknown_fields` 下新字段的兼容；默认 JSON 与默认值一致；提示文字同步 |
| WP37、WP38 | 表头在第 1 行、没有标题行；数值单元格的值和系统一致；身份证号默认掩码；只写计发的人；有日志；`rosters.rs` 只改了可见性、O 列的表头取 `export_header`（修订版加） |
| WP39 | 幂等；不重建演示库；全部编造；全部界面测试重跑过；走的是各用例的 `_in` 主体而不是用仓储函数硬写，月份从 `at` 推出，`service.rs:436` 没被改（修订版加） |
| WP40 | 只在临时目录建库；两种比对都输出；连续两个月的样例第二个月 R 一致；真实数据不进仓库（修订版加一处） |
| WP41 | 封账演练的每一步都有断言；`table_heights.rs` 覆盖新页面；没有"施工中" |
| WP42 | 结论都有证据；`AGENTS.md` 只动了第 0、10 节；`docs/phase1-design.md` 只新开了一节（修订版加） |

## 六、施工约束（每个施工者开工前必读）

以下各条原样执行，不得变通：

- 不改 AGENTS.md（第 0 节进度、第 10 节新增踩坑除外）。
- 不新增依赖。
- 不碰 data/ 和 target/release/演示版。
- 测试和示例数据全部编造。
- 不做物理删除。
- 已封账月份的结果不能修改。
- 提交前 cargo fmt --all --check、cargo clippy --workspace --all-targets -- -D warnings、cargo test --workspace 必须通过。
- 会弹真实窗口的检查运行前告知使用者。
- 不提交 git。

由上面几条和 `AGENTS.md` 推出来的具体做法：

- 不新增依赖，也就**不升级** `gpui-kit`、不 `cargo update`；`Cargo.lock` 不该有任何变化（修订版：小验证并进了现成的 `spikes/p0-validation`，不再新增 workspace 成员，根 `Cargo.toml` 也不动）。
- 不碰 `data/` 和 `target/release/演示版`：要看现行工资表的结构，用二期方案 2.2、5.2 的文字；要在"已有的库"上试迁移，用演示库或测试库的**副本**，并且把 `HR_SYS_DATA_DIR` 指向副本所在的临时目录。
- 不做物理删除：作废用 `voided` 或 `active = 0`；"重新取名单"移出的人只是置 0。
- 已封账月份的结果不能修改：服务层的 `ensure_editable` 加数据库触发器，两道都要有；不提供解除封账。
- 会弹真实窗口的检查（小验证的截图、各页面的截图核对）运行前告诉使用者，不移动使用者的指针、不占剪贴板。各页面的截图核对用一期的脚本，只投递鼠标消息；小验证的截图不投递任何消息——程序自己把页面置成目标状态再截（WP0，第 2 轮修订：验证工程的 `src/win.rs` 里没有投递鼠标的函数，不新增 `unsafe` 就加不了）。
- 不提交 git：每个包做完，改动留在工作区，交付说明里列出改动的文件；回退按第七章的办法。
- 另外两条来自 `AGENTS.md`、这里再提一次：不可逆的操作（迁移、批量导入）之前程序自动备份，备份做不成就不往下做；界面上只提供"作废"不提供"删除"。

## 七、施工顺序建议、风险与回退

### 7.1 施工顺序建议

按里程碑推进，每个里程碑结束时三条全局命令必须通过：

| 里程碑 | 包 | 结束时应该能看到 |
|---|---|---|
| M0 口径答复之前就能做的 | WP0、WP1、WP2、WP3、WP5、WP6、WP7、WP8、WP36 | 小验证的结论；十张空表；全部公式的单元测试通过；快照样例能复算。这一段的代码全是参数化的：多数口径答复来了只改数据，个别要改模块或追加模块（见 1.4） |
| M1 服务层打通 | WP4、WP9～WP19、WP37 | 在测试里能建月份、算工资、核对税额、封账、复算、导出 |
| M2 页面 | WP20、WP22、WP21、WP23、WP24、WP25、WP26、WP27、WP28、WP29、WP30、WP31、WP32 | 四个页面都能用，每一页有截图 |
| M3 一期的改动与交付 | WP33、WP34（按答复）、WP35（按需）、WP38、WP39、WP40、WP41、WP42 | 演示库补齐；封账演练走通；验收记录 |

- M0 和 M1 的一部分可以同时做：WP0 → WP22 这条界面线（只依赖小验证）可以和服务层并行。
- 口径答复到来时，对照 1.4 的表找到"答复不同时要改什么"，是改数据的直接改，是改模块的排进对应里程碑的末尾，是推翻设计的停下来回到本文。
- 问题 22（发薪日）和问题 9（启用月）的答复决定演示数据的月份和期初累计数，WP39 之前必须有。
- 问题 13 的答复决定 WP33、WP34 做不做，M3 开始前必须有。
- 每个里程碑结束由使用者试用确认，再进下一个（同一期的做法，一期设计方案第 13 节）。

### 7.2 风险

| 风险 | 什么时候会暴露 | 对策 |
|---|---|---|
| 可编辑表格做不出想要的手感 | WP0 | 做法 B：弹出一个小表格窗口编辑，窗口里是一张普通的表；导入文件作为补充入口。工资怎么算不受影响 |
| 口径答复和默认口径差得远 | 任何时候 | 对照 1.4：多数只改数据；要改模块的排到对应里程碑末尾；要推翻设计的（个税不在系统里算、封账要能解除、要加工资口令）停下来先改二期方案和本文 |
| 把工资月份当成累计月份 | WP5、WP9、WP10 | 两个类型分开；评审清单第 2 条；跨年的单元测试 |
| 同一税款所属期两笔算错 | WP5、WP9、WP16 | 减除费用只计一次、专项扣除按合计；单元测试；界面提示 |
| 输入装配漏了一块，复算不一致 | WP9、WP17 | 快照自包含、复算用同一个 `calculate`；样例每次重算；封账演练的最后一步就是复算 |
| 老库升级后旧程序打不开 | WP2 之后 | 结构版本变新之后，旧版本的程序会拒绝打开（`crates/hr-storage/src/lib.rs:100-103`）。升级演示库之前先留一份升级前的备份，回退见 7.3 |
| 示例数据一变，全部界面测试受影响 | WP39 | 金额、行数、行号都不写死，按姓名找行（`AGENTS.md` 第 10 节）；补缺幂等 |
| 单元格里的中文输入法 | WP0、WP23 | 自动测试覆盖不到；请使用者在小验证时试一次，`AGENTS.md` 第 9 节的人工实测一并做掉 |
| 现行表的表头文字和预置的对不上 | WP37、WP40 | 表头文字是数据（`pay_item.name`），对不上就改数据；对账时由使用者逐字核对 |
| 历史数据对不了账 | WP40 | 差异逐条归因（取整、驻村补贴、断链）；通过标准待问题 27；拿不到脱敏副本就对不了，如实报告 |
| 工资数据很敏感 | 全程 | 真实数据不进代码库、不进日志、不进 AI 对话（红线 1、全局规范第 7 节）；日志不写金额；导出、查看完整身份证号都留痕 |
| 封账后才发现税额差异，以后的累计对不上扣缴端 | WP9、WP15 | 记成"税款差额"（补充口径 C）；WP9、WP15 的验收里盯住"下月 R 与扣缴端一致"（修订版加） |
| 封账的先后没有保证，累计装配漏掉一期 | WP9、WP17 | `close_check` 的两条拦住的原因（补充口径 D）；服务分册已经写进 4.8（修订版加） |
| R 列的历史对账拿不到扣除记录和期初累计数 | WP40 | 工具收三个可选输入、一次吃连续多个月；拿不到时如实报"个税断链"，写进验收记录的已知限制（修订版加） |
| 可编辑表格和一期的 `table_fit::host` 放在一页里不共存（表格缩回表头那么高，只查数据的测试发现不了） | WP22、WP23 | 小验证的工程依赖不到 `hr-ui`，查不了；WP22 的验收里专门有一条 `the_grid_gets_real_height_inside_table_fit_host`，WP23 接进工资表页面后再截图核对一次（第 2 轮加） |
| 小验证的自动截图没有投递鼠标消息，"双击进入编辑"在真实窗口里的样子没有自动看到 | WP0 | 结论文档里写明；请使用者人工双击试一次，和中文输入法一起（1.6 第 6 条）；双击之后的每一步（编辑框、Tab 跳格、粘贴预览）截图里都有（第 2 轮加） |

### 7.3 回退

- **代码**：不提交 git，所以每个包的改动都在工作区里。回退一个包，按 4.2 的归属表和该包的文件清单，把**新增**的文件删掉、**修改**的文件用 `git checkout -- <文件>` 恢复（接力文件回退到链上更早的那个包之后的状态，要连同后面的包一起回退）。所以接力链上的包要一个做完立刻验收，再做下一个。
- **数据（迁移）**：004 只加表、不改旧表的数据，升级前的备份（`pre-migrate-` 开头）就是回到升级前的办法：用备份恢复（备份页的"恢复"，恢复前还会再做一份，`crates/hr-app/src/system.rs:289-315`）。注意结构版本变新之后旧版本的程序打不开新库（7.2），要回到旧程序就得连数据一起回到备份。
- **不想回退代码时**：多出来的十张空表留着无害。
- **WP33、WP34（内退）**：只往 `salary_standard` 里加记录，内退信息表的数据不变；回退代码后这些薪酬标准记录留着，不影响一期功能。
- **WP35（状态属性）**、**WP36（掩码）**：都是加法。老库里没有这些字段时按默认值，回退代码后无影响。
- **WP39（演示数据）**：补缺之前自动备份（`before-import-` 开头）；补错了用那份备份恢复，或者关掉程序后换回原来的演示库副本。
- **WP0（小验证）**：删掉 `spikes/p0-validation` 里新增的三个文件，把它 `Cargo.toml`、`src/lib.rs` 里的两处改回去；不涉及数据（修订版加）。

## 八、交叉评审的裁定（第 1 轮修订新增，第 2 轮追加 8.7，第 3 轮追加 8.8）

评审的 12 条意见和四个分册列出的缺口——存储与服务分册 0.2 的 12 条、领域分册 5.2 的 14 条、界面分册 8.1 的 26 条、交付分册第七章的 13 条，共 65 条——在这里逐条给结论。本次修订只改了本文；要分册跟着改的集中在 8.6，没有动它们的文件。裁定分三种：**采纳**（照意见或分册的暂按做法定下来，契约已经改了）、**不采纳**（写明理由）、**定了但和意见的写法不同**（写明差在哪）。修订时核对过的代码位置写在表里；没有运行任何构建或测试。

### 8.1 评审的 12 条意见

| # | 意见 | 裁定 | 改在哪里、怎么改 |
|---|---|---|---|
| 1 | WP1 给 `ItemAttrs` 加字段，三处完整的字面量编译不过 | 采纳 | 核对过：仓库里 `ItemAttrs {` 的完整字面量只有 `crates/hr-domain/src/roster.rs:1043-1046`、`crates/hr-app/src/seed.rs:40-43`、`:59-62` 三处（`ItemAttrs` 派生了 `Default`，`crates/hr-domain/src/model.rs:189`）。WP1 的文件清单加上这三处"只补 `pay: None`"；4.2 里 `roster.rs`、`seed.rs` 两行改成接力（WP1 → WP33、WP1 → WP4）；WP1 的验收把 `cargo check --workspace` 换成硬门禁 `cargo clippy --workspace --all-targets -- -D warnings`；2.8 加了一行 |
| 2 | 接力链上只有 WP23、WP38 写了前一个包 | 采纳；WP38 的一处不采纳 | WP24 加 WP23、WP25 加 WP24、WP26 加 WP25、WP32 加 WP31；4.1 写明"链上后一个包的依赖里要写前一个"，4.4 列了链。它们的"可并行"里本来就没有彼此（脚本核对过没有依赖冲突）。**WP38 不加 WP31、WP32**：它只改工资表页面的 `payroll.rs`、`payroll/view.rs`，依赖里已经有 WP26，而 WP26 依次在 WP23、WP24、WP25 之后；WP31、WP32 在工资规则页面那条链上，和 WP38 没有共同的文件，加进去只会把它不必要地往后推 |
| 3 | 归属表漏了分册要改的一期文件 | 采纳；`Go` 的变体归 WP20，不归 WP34 | 4.2 补了 `crates/hr-ui/src/support.rs`（接力 WP20 → WP21 → WP26）、`src/shell.rs`（WP20，只改 `go`）、`src/pages/roster.rs`（WP21，只把 `export_dir` 挪走）、`crates/hr-app/src/rosters.rs`（接力 WP33 → WP37，只改可见性）、`docs/phase1-design.md`（WP42，只新开一节）；对话框的叠画测试写进各界面包自己的 `tests/pay_*_ui.rs`，`a11y_ids.rs` 只加四个页面。和意见不同的只有一处：`Go::SalaryStandard(EmployeeId)` 由 **WP20** 加——`Go` 定义在 `crates/hr-ui/src/support.rs:744`、处理在 `crates/hr-ui/src/shell.rs:359-371`，是导航上的事，WP20 正管导航；WP34 是条件包，公共的跳转不该取决于问题 13 的答复。代价是 WP20 给薪酬标准的空壳页留一个空操作的 `pick`，WP27 做成真的 |
| 4 | 总纲没有吸收四个分册指出的缺口 | 采纳 | 逐条见 8.2～8.5，契约改在 3.1、3.3、3.5、3.6。开工前必须先定的几条都定了：`EmployeePayInput.overrides`（3.3）；`TaxHistory` 的注释改成"本期之前、月份数含本期已认领的月份"（3.3）；`AdjustmentInput.in_union_base` 加上，界面上的勾选框变得管用（3.3 第 9 步）；补扣的金额在**界面**取负（1.5 第 11 条）；预扣率表的类型定义在 `pay_rule.rs`（3.3）；`EntrySource`、`PreviewCell` 的文字和取整标记、`preview_sheet_import` 带回 `changes`、O 列的 `export_header`、`CloseCheck` 的结构（3.1.1、3.6） |
| 5 | 公积金的例子和预置属性打架 | 采纳 | WP11、WP6 的验收改成"填 1,234.40 存成 1,234.00、填 1,234.56 存成 1,235.00"，3.4 写明四舍五入。`service.md` 7.2 的测试要跟着改，`delivery.md` 试-18 交付分册已经改了（8.6） |
| 6 | 演示数据两册做法相反；计算时间的来源没定 | 采纳，按存储与服务分册的 `_in` 主体方案 | WP39 写死：`sample.rs` 里加 `pay_demo_in(tx, at, by, only_missing)`，在 `fill` 的事务里调各用例的 `_in` 主体，每一步各有日志，计算时间和日志时间取传进来的 `at`；不动 `service.rs`，`crates/hr-app/tests/service.rs:2613-2630` 那条"第二次补缺不再记日志"的断言不变（核对过 `:2630`）；两个演示月份从 `at` 推出（交付分册 3.1 的结论）。`delivery.md` 3.10、3.11 已经按这个改了；`service.md` 6.1、6.2 的常量月份和 `Vec<&'static str>` 要改成从 `at` 推出（8.6） |
| 7 | 封账后的税额差异在契约里没有落点 | 采纳 | 新增 `AdjustmentKind::TaxDifference`（3.1.7、补充口径 C）：挂在编辑中的月份上、关联已封账的原月份、不计税、金额带符号、原因必填；装配以后各月的累计时，原月份的已预扣税额 = 存下的 R − 税款差额之和（3.3 的 `TaxHistory` 注释、WP9 和 WP15 的验收）。`ui.md` 5.3 加这个选项、`service.md` 3.4 补这一句（8.6） |
| 8 | 对账工具的输入不够，R 列只能报"个税断链" | 采纳 | WP40 重写：一次吃多份工资表，同一个临时库里先封第 1 个月再算第 2 个月；三个可选输入（扣除与期初数的表、姓名–工号对照表、扣缴申报表）；验收加"连续两个月、第二个月 R 一致"的样例；拿不到扣除与期初数时 R 列只能报"个税断链"，写进 1.2 和 7.2 |
| 9 | WP22 的验收命令够不着私有的模块 | 采纳，选"公开模块"这一支 | 4.2、WP22：`pub mod editable_grid;`，文档注释写明只给本 crate 的页面和测试用；验收命令不变。没选"模块内单元测试"是因为项目的界面测试都在 `tests/` 下（`AGENTS.md` 第 6 节），`tests/common/mod.rs` 的公用工具只有集成测试用得上 |
| 10 | WP41 的依赖漏了几个包 | 采纳 | 加 WP16、WP19、WP28、WP31、WP32、WP38 |
| 11 | 新的验证工程违反 `AGENTS.md` 第 3 节的字面 | 采纳，选"并进 `spikes/p0-validation`"这一支 | WP0 改成在该工程里加 `src/editable.rs`、`src/editable_main.rs`、`tests/editable_grid.rs`，只动它的 `Cargo.toml` 和 `src/lib.rs`；根 `Cargo.toml`、`Cargo.lock` 都不变；WP42 不用改第 3 节。理由：第 3 节只对这一个工程开了口子，改它要使用者确认；并进去还能直接用 `src/win.rs` 里现成的函数（`spikes/p0-validation/src/win.rs:21`、`:32`），不新增 `unsafe` |
| 12 | 期初累计数的导入没有用例 | 采纳，推迟 | 1.2 写明第 1 步不做文件导入（扣缴端导出格式没有样例，问题 24）；WP29、3.6 同步；`ui.md` 2.3.2 本来就只做手工录入，不用改 |

### 8.2 存储与服务分册 0.2 的 12 条

| # | 问题 | 裁定 | 结论 |
|---|---|---|---|
| 1 | 改成扣缴端数的 R 进不了 S、T、U、V | 采纳 | `EmployeePayInput.overrides: Vec<(String, i64)>`（3.3）；`calculate` 采用它、继续算后面的项；服务层从 `origin = override` 的格装配 |
| 2 | `set_entries` 不知道改动从哪来 | 采纳 | 加参数 `source: EntrySource`，`EntryEditReport.source` 改成枚举（3.6、3.7） |
| 3 | 期初累计数的导入没有用例 | 采纳它"只有录入"的做法，导入推迟 | 1.2；日志写"录入"；`tax_opening.source` 只会是 `typed` |
| 4 | 实发为负的提醒没有出口 | 采纳它的做法 | `PeriodOutput` 不加字段；服务层按 `net_cents < 0` 生成提醒（3.3 第 11 步改了） |
| 5 | 字典合并会和封账触发器打架 | 采纳 | 3.8：「不计发原因」那一行只改写编辑中月份的行 |
| 6 | 触发器的范围比总纲的字面严 | 采纳，连同它多加的那个触发器 | 2.7、3.1.11：所属月份不是编辑中都拦；`closed` 改不回别的状态 |
| 7 | 封账的先后顺序没有规定 | 采纳 | 1.5 第 9 条、补充口径 D、`close_check` 第 ⑦⑧ 条 |
| 8 | 年度薪酬算不算公式项 | 采纳 | 3.1.6、3.6：来源是公式**或薪酬标准**的项目都由计算写入 |
| 9 | `category` 的领域类型 | 采纳 | `Option<NoTaxCategory>`（3.1.7、`AdjustmentInput`） |
| 10 | `close_check` 看不到封账说明 | 采纳 | `close_check(month)` 的签名不变；第 ⑤ 条的文字写明"确实拿不到的，封账时在说明里写原因"；`close_period` 说明非空时这一条不算拦住 |
| 11 | `preview_sheet_import` 的结果不能直接交给 `set_entries` | 采纳 | `EntryEditPreview.changes`（3.6）：两种预览都把要去写的那一份带回来 |
| 12 | 期初累计数的默认值和提醒没有出口 | 采纳，结构略有不同 | `tax_opening_drafts`、`TaxOpeningReport` 进 3.6。提醒用带工号、姓名的 `TaxOpeningWarning`，不是它建议的 `Vec<(EmployeeId, String)>`——界面要显示姓名（1.5 第 10 条），`service.md` 4.4 要照此改类型 |

它修订时比意见多走的四步都是默认口径、请评审确认，本文都采纳：

- (a) 手工填的"其他扣除"项仍从各份快照取、加进 `history`，只有**扣除记录**那一部分改按"应扣"算。写进 `TaxHistory` 的注释和 WP9 的验收。
- (b) 同一期前几笔封账之后才登记、起始月落在本期的扣除，由编辑中的后一笔补认领（本笔 `extra_deduction_cents = max(0, 应扣月合计 − 前几笔快照里认领的数)`）。写进 3.3 的 `extra_deduction_cents` 注释。
- (c) 起始月不晚于期初累计数截至月份的那一段不补扣（期初数以扣缴端的数为准，要补就改期初数）。提示语归服务分册。
- (d) `check_opening` 用的个税参数按 `as_of_month` 那一期取。写进 3.6 的 `save_tax_openings`。

它要总纲改的两条——封账顺序写进 1.5（第 9 条）、`save_tax_openings` 的返回类型和 `tax_opening_drafts` 写进 3.6——都改了。

### 8.3 领域分册 5.2 的 14 条

| # | 问题 | 裁定 | 结论 |
|---|---|---|---|
| 1 | `PeriodInput` 的字段不能全部派生 serde | 采纳它的做法 | 2.6、3.2：`Date`、`YearMonth`（连带 `PayMonth`、`TaxPeriod`）用文本适配，`define_id!` 加派生（WP1 在 `model.rs` 里改，核对过 `crates/hr-domain/src/model.rs:12-24`、`crates/hr-domain/src/dates.rs:11-12`、根 `Cargo.toml:66` 的 jiff 没开特性）；不改 `dates.rs`、不开特性，根 `Cargo.toml` 不动 |
| 2 | 改过的 R 没有进 `calculate` 的入口 | 采纳 | 同 8.2 第 1 条 |
| 3 | 税表的类型排在 `tax.rs` 名下，WP3 要先用 | 采纳 | 三个类型定义在 `pay_rule.rs`（WP3），`tax.rs` 里 `pub use` 转出（3.3） |
| 4 | 勾了"计入应发"的调整会不会重复计算 | 采纳它的读法 | 3.3 第 5、7、10 步：计入应发的调整在 J 里，第 7 步和第 10 步只加**不计入应发**的 |
| 5 | `TaxHistory` 的注释和同期第二笔的算法对不上 | 采纳 | 3.3：注释改成"本期之前"、`months_employed` 含本期已认领的月份 |
| 6 | `PeriodOutput` 没有提醒的栏目 | 采纳 | 同 8.2 第 4 条 |
| 7 | `AdjustmentInput` 没有带"是否计入工会经费基数" | 采纳，加字段 | `AdjustmentInput.in_union_base`；3.3 第 9 步按手工项的同一规则算；界面上的勾选框保留 |
| 8 | `category` 的领域类型 | 采纳 | `Option<NoTaxCategory>` |
| 9 | 快照清单里有"扣除记录"，`PeriodInput` 里只有月合计 | 采纳它的做法 | 2.6 改成只存本笔认领的扣除额合计，记录清单不进快照 |
| 10 | `ReplayDifference` 只能表达金额差异 | 部分采纳 | 领域层的 `ReplayDifference` 不变；`ReplayReport` 加 `notes`，差异条目改成带工号、姓名、项目名称的 `ReplayMismatch`（3.6）。计不计发、改过的 R、备注不一样和解码失败一样只计入人数、写进 `notes` |
| 11 | WP11 的公积金例子 | 采纳 | 同意见 5 |
| 12 | 整月报错和一个人的问题没列全 | 采纳 | 3.3 写全四条整月的检查；`DomainError.field` 的取值照领域分册 1.4 |
| 13 | `pay.holidays` 既"缺了报错"又"参考值为空" | 采纳 | 3.3 的 `resolve`、3.5：没有版本时当成空清单 |
| 14 | 封账后的税额差异没有落点 | 采纳 | 同意见 7；领域分册不用改——它只要求装配出来的 `history.tax_paid_cents` 是实际扣缴的数，本文照这个定了装配方法 |

### 8.4 界面分册 8.1 的 26 条

| # | 问题 | 裁定 | 结论 |
|---|---|---|---|
| 1 | 封账确认要和上个月并排、变化大的标黄，`CloseCheck` 里没有 | 采纳 | 二期方案第 4 章的功能清单确有这一项（`docs/phase2-plan.md:182`，P1）。`CloseCheck` 加本月、上个月的 `MonthTotals` 和 `changes`（每项的变化、比例、"变化大"的标记）；阈值做成参数 `pay.close_change_ratio`（3.5，参考值 0.10）；WP17 算、WP24 画 |
| 2 | 复算和粘贴预览里只有编码，界面要做名称翻译 | 采纳 | 1.5 第 10 条；`ReplayMismatch` 带工号、姓名、项目名称，`PreviewCell` 带工号、姓名、项目名称；`ReplayReport.notes` 放整行的原因（3.6） |
| 3 | 结构化参数"行和值文本"的编解码没有公开函数 | 采纳 | 3.3 的 `pay_rule.rs` 加 `parse_/format_withholding_table`、`parse_/format_deduction_standards`、`parse_/format_holidays` 和 `resolved_versions`；界面不拼 JSON。**领域分册要补函数**（它现在只有 `parse_deduction_standards`，8.6） |
| 4 | 工资表页"显示完整身份证号"没有用例 | 定了：第 1 步不做 | 1.2、3.7：页面上只有掩码，完整值只在导出时勾选。"使用者要不要"留在验收记录的问题清单里，要的时候再加按月份的用例 |
| 5 | `PayWarningView` 的字段要定稿 | 采纳 | 3.6，照存储与服务分册的字段 |
| 6 | 新建月份对话框没有预填值 | 采纳 | `next_period_defaults`（3.6、WP10）；`TaxPeriod::of` 在 3.3 写明。**存储与服务分册要加这个用例**（8.6） |
| 7 | 一期的选列对话框是私有的 | 照它的写法做，不用谁定 | 在 `pay/` 里照着另写，不改一期的文件 |
| 8 | 补扣的金额由谁取负 | 定在界面 | 1.5 第 11 条、3.6：界面把"补扣多少"换成负数再交服务层，服务层只认符号。取负是"把使用者的输入变成契约的数"，属于采集输入，不是业务计算，界面分册的读法成立 |
| 9 | 薪酬标准、扣除记录、补差的清单不带姓名 | 采纳 | `SalaryStandardRow`、`TaxDeductionRow`、`AdjustmentRow`（3.6），三个用例的返回类型跟着改。**存储与服务分册要改返回类型和测试**（8.6） |
| 10 | `PayPeriodView` 没有作废的三栏 | 采纳 | 3.6 |
| 11 | 期初累计数没有导入用例 | 推迟 | 同意见 12 |
| 12 | 合计行画在表格下面会不会对不齐 | 不改契约 | WP0 的结论；对不齐就改成表格的最后一行 |
| 13 | 小验证 30×27 列，页面 26 列 | 不用改 | 多出的列当"使用者后加的项目" |
| 14 | 存储与服务分册草拟的展示结构待总纲采纳 | 采纳 | 全部写进 3.6，改过的几处标了"修订版" |
| 15 | WP34 要给 `Go` 加变体 | 采纳，归 WP20 | 同意见 3；`ui.md` 2.2.2 里"做 WP34 时再加"要改成"WP20 已加好" |
| 16 | `PreviewCell` 显示不出文字项的新旧值和哪几格被取整 | 采纳 | `PreviewCell` 加 `old_text`、`new_text`、`rounded`（3.6） |
| 17 | `set_entries` 不知道来源 | 采纳 | 同 8.2 第 2 条 |
| 18 | `preview_sheet_import` 的结果要自己拼回 `EntryChange` | 采纳 | 预览里的 `changes` 直接交给 `set_entries`；文字项能不能从文件导入由服务分册的导入用例定，能导入的话 `changes` 里就带着 `text` |
| 19 | 编辑中的月份改不了计划发放日期 | 不做 | 1.2：新建时填，封账时填的日期就是最后的计划发放日期（3.1.4）。使用者提出要再加用例 |
| 20 | 手工加入的人没有"移出名单"的入口 | 采纳 | `remove_member`（3.6、WP10）：只对手工加入的行，置 `active = 0` 不删除，要原因、记日志。`ui.md` 2.1.6 要改（8.6） |
| 21 | 新增工资项目的编码由谁起 | 采纳 | 服务层起（3.6、WP14）；界面不设编码一栏 |
| 22 | 导出的建议文件名要在"另存为"之前拿到；`export_dir` 是私有的 | 采纳 | `export_file_names`（3.6、WP37）；`export_dir` 挪进 `support.rs`（WP21）。**存储与服务分册要加这个小函数**（8.6） |
| 23 | 导出确认框要列"有在岗却按固定月金额发的人" | 不采纳 | 第 1 步不做。名单与核对的差异已经把"名单口径和薪酬标准的发法不一致"列成解释不了的情况（`MemberDiff.unexplained`），装配时这种人还会被挡在输入之外并提示重新取名单（存储与服务分册 3.3 第 4 步）；导出确认框再列一遍是重复。使用者提出再加 |
| 24 | 界面测试要服务层提供写编造工作簿的函数 | 采纳 | `write_standards_workbook`、`write_agent_tax_workbook`（3.6、WP18、WP19），同一期 `hr_app::sample::write_roster_workbook`（`crates/hr-app/src/sample.rs:1684`）的做法 |
| 25 | 多人登记要整批一个事务；`support.rs` 没有归属 | 采纳 | `save_adjustments`（3.6）；`support.rs` 接力 WP20 → WP21 → WP26，`pick_many_field` 归 WP26 |
| 26 | `off_reason` 是编码还是名称；`off_note` 页面上看不到 | 采纳 | 3.6：`off_reason` 是名称，加 `off_note` |

### 8.5 交付分册第七章的 13 条

| # | 问题 | 裁定 | 结论 |
|---|---|---|---|
| 1 | 一期写 Excel 的样式"一行不改直接用"做不到；`export_dir` 是私有的 | 采纳 | 2.8、4.2：`rosters.rs` 只把五个私有项改成 `pub(crate)`，接力 WP33 → WP37（WP33 是条件包，跳过时由 WP37 改；做了就顺手改）；`write_workbook` 固定先写标题行这一点不动，工资表另写。`export_dir` 归 WP21。核对过私有项的位置：`crates/hr-app/src/rosters.rs:90`、`:107`、`:249`、`:261`、`:293`；`crates/hr-ui/src/pages/roster.rs:88` |
| 2 | `docs/phase1-design.md` 没有归属 | 采纳 | WP42，只新开一节 |
| 3 | 截图的文件名和编号两套写法 | 定 (a) | 文件名按契约 `phase2-<页面>-*.png`，编号只写进 `acceptance.md` 的索引。不改成一期的 `impl-NN-`：界面分册的截图已经按这个前缀起名，改了三处都要动 |
| 4 | O 列的表头靠改数据对不上现行表 | 采纳 | `pay_item.export_header`（3.1.1、3.4、WP2、WP37）；现行表的原文待核实（1.6 第 8 条） |
| 5 | WP39 的落点 | 已由存储与服务分册定，本文采纳 | 同意见 6 |
| 6 | `sample.rs` 会很长 | 采纳 | 4.2 允许 WP39 新增 `crates/hr-app/src/sample/pay.rs` |
| 7 | 示例里两位内退人员的内退记录没有金额 | 采纳 | WP39：新建示例库时填上税前数，补缺时不改已有的内退记录 |
| 8 | 工资表页"显示完整身份证号"没有用例 | 定了：第 1 步不做 | 同 8.4 第 4 条；`delivery.md` 2.3、1.7、问题 8 已经按这个写 |
| 9 | 实发为负时工会经费的基数 | 采纳，待使用者确认口径 | 3.3 第 9 步、补充口径 B |
| 10 | 对账工具的输入不够 | 采纳 | 同意见 8 |
| 11 | `history` 里累计专项附加扣除怎么装配 | 采纳 | 3.3 的 `TaxHistory` 注释、WP9 的验收；`domain.md` 3.1 第 4 条要改一句（8.6） |
| 12 | WP39 依赖 `with_sample` 里的固定时间戳 | 采纳 | 2.8、4.2 写明 `crates/hr-app/src/service.rs:436` 那一行不要动；演示月份从 `at` 推出（WP39）；`service.md` 6.1、6.2 要改常量和 `Vec<&'static str>`（8.6） |
| 13 | 封账时填的日期和计划发放日期是什么关系 | 采纳 | 3.1.4、3.6 的 `close_period` |

它要总设计补进开发方案的三条——第 9 步的负基数、`planned_pay_date`、WP9 的 `history` 取法——都补了。

### 8.6 要各分册跟着改的（本文没有动它们的文件）

四位设计师修订各自分册时提给总纲的要求都已经在本文落地（存储与服务分册的 4、5 两条，界面分册的 (a)(b)(c)，交付分册的①～⑤）。反过来，本文第 1 轮改了契约，各分册要照着改的如下；行号是修订时读到的，以内容为准。**四个分册在第 1 轮之后已经各自回改过一轮**（它们的第 2 轮修订说明里说了改了哪里）；下面哪一条它们还没改到的，仍然按这一节，第 2 轮新提出的要改之处在 8.7 的末尾。

**`docs/phase2-dev/service.md`（存储与服务）**

- 0.2 的 12 条按 8.2 回写结论。其中 4.4 的 `TaxOpeningReport.warnings` 改成 `Vec<TaxOpeningWarning>`（带工号、姓名、文字），`TaxOpeningDraft` 的字段照总纲 3.6。
- 加三个用例：`next_period_defaults`（4.1）、`remove_member`（4.2）、`export_file_names`（4.11，一个小函数，规则照交付分册 1.6 的文件名）；`salary_standards`、`tax_deductions`、`adjustments` 的返回类型改成 `SalaryStandardRow`、`TaxDeductionRow`、`AdjustmentRow`（4.2、4.3、4.4、4.6 和七里的测试名跟着改）。
- 4.6 加 `save_adjustments` 和"税款差额"的校验（总纲 3.6 的规矩）；3.4 补一句"`history.tax_paid_cents` = 存下的 R − 税款差额之和，同期的前几笔照样更正 `already_withheld_cents`，已作废月份里的记录不算"。
- 4.8 的 `CloseCheck` 换成总纲 3.6 的结构（本月、上个月的 `MonthTotals`，`changes`，阈值 `pay.close_change_ratio`）；`set_entries` 加 `source` 参数，`EntryEditPreview` 加 `changes`；WP14 写清编码怎么起。
- 004：`pay_item` 加 `export_header` 列；`pay_period` 加"已封账不能改回编辑中"的触发器；三个封账触发器的条件改成"所属月份不是编辑中"。
- 6.1、6.2 的 `DEMO_CLOSED_MONTH`、`DEMO_OPEN_MONTH` 改成从 `at` 推出的两个月份（已封账 = `at` 所在月的上一个月，编辑中 = `at` 所在月），`TopUp.payroll` 改成 `Vec<String>`（它自己的修订说明和交付分册的①）；6.1 的演示数值以交付分册 3.4～3.8 为准（②）；7.2 的 `provident_fund_is_rounded_to_yuan_and_reported` 改成 1,234.40 → 1,234.00（③）。
- WP18、WP19 各加一个写工作簿的公开函数（总纲 3.6）。

**`docs/phase2-dev/domain.md`（领域计算）**

- 1.3 补 `pay_rule.rs` 的编解码函数（`parse_/format_withholding_table`、`format_deduction_standards`、`parse_/format_holidays`；`parse_deduction_standards` 和 `resolved_versions` 它已经有了）。**已做**：它放在 1.2 的签名块里，内容和总纲 3.3 一致，放在哪个小节不要紧（第 2 轮核对）。
- 2.10：`AdjustmentInput` 加 `kind`、`category`、`in_union_base`；第 9 步的"一次性发放和补差不进基数"改成按 `in_union_base` 算；第 10 步注明税款差额也进实发。
- 3.1 第 4 条"其他扣除：那一期认领的扣除额"改成"按扣除记录起止月份算出来的那一期应扣的数（一个税款所属期只算一次，人在名单里即可；手工的其他扣除项仍取各份快照）"——存储与服务分册的修订说明 1 和交付分册问题 11 的同一个要求；`check_opening` 写明参数按 `as_of_month` 那一期取（它的修订说明 3）。
- `pay_rule`：`PayRuleSet` 加 `close_change_ratio`，`resolve` 对 `pay.holidays` 没有版本时当成空清单。

**`docs/phase2-dev/ui.md`（界面）**

- 2.2.2 的"做 WP34 时再加"改成"`Go::SalaryStandard` 由 WP20 加好，WP34 直接用"。
- 6.1：`a11y_ids.rs` 只加四个页面，各对话框的叠画测试写进各包自己的 `tests/pay_*_ui.rs`（它现在写在 `a11y_ids.rs` 名下的那一段）。
- 5.3：加"税款差额"这个种类（关联已封账的原月份、不计税、金额带符号、原因必填）；多选登记改用 `save_adjustments`，不再"逐人调用、停在第一个被拒绝的人"；补扣在界面取负（它已经这么写）。
- 5.6：封账确认框加"本月 / 上个月"并排和"变化大"标黄（`CloseCheck.this_month`、`previous`、`changes`）；"拦住的原因"清单加"税款所属期更早的月份还在编辑中"和"同一税款所属期里排在前面的月份还没封账"。
- 期初累计数向导保存后显示 `TaxOpeningReport.warnings`（带姓名）；5.8 复算结果的条目带姓名和项目名称，整行的原因在 `notes`；5.9 粘贴预览用 `PreviewCell` 的 `old_text`、`new_text`、`rounded`；5.10 从文件导入直接用预览里的 `changes`。
- 2.1.6 加"移出名单"（手工加入的人，要原因）；2.1.1 新建月份用 `next_period_defaults` 预填；5.11 导出用 `export_file_names`（`export_dir` 已在 `support.rs`）；8.1 第 25 条的 `pick_many_field` 归 WP26、写在 `support.rs` 里。

**`docs/phase2-dev/delivery.md`（导出、演示数据、测试与文档）**

- 第七章的问题 1、2、3、4、6、8、10、12 已定（8.5），把"待总设计"的字样去掉；演示月份从 `at` 推出已在总纲 WP39 写死。
- 对账工具的用法（5.2）按 WP40 重写：一次吃多份工资表、三个可选输入；缺"扣除与期初数的表"时 R 列的已知限制要进验收记录。
- 封账演练 ⑦ 里"下月登记的税款差额（退还多扣税款）"是"税款差额"这种记录（第 2 轮改正序号：原来写成 ⑥，⑥ 是扣除记录起始月那一步）；自动测试加"下月 R 与扣缴端一致、作废那笔之后累计变回去"。

### 8.7 交叉评审第 2 轮的裁定（第 2 轮修订新增）

评审的 4 条意见和四个分册第 2 轮修订说明里要总纲定的事项——领域分册 3 条（它的 5.2 第 15～17 条）、存储与服务分册 5 条、界面分册 4 条、交付分册 2 条——逐条给结论。修订时同样没有运行任何构建或测试，没有改动本文以外的文件。工作包的依赖和可并行没有变，只改了文字（验收项多了几条）。

**评审的 4 条意见**

| # | 意见 | 裁定 | 改在哪里、怎么改 |
|---|---|---|---|
| 1 | WP7 的验收还写着"实发为负进 `warnings`"，和 3.3 第 11 步"`PeriodOutput` 没有 `warnings`"矛盾 | 采纳 | WP7 的验收改成"实发为负金额照算、`net_cents` 是负数（提醒由服务层生成）" |
| 2 | 3.6 的规矩"选'不计税'必须选名目，选别的计税方式时名目为空，`in_gross`、`in_union_base` 一律写 0"——"一律"读得成"所有计税方式都写 0" | 采纳 | 3.6 拆成两句：选"不计税"时名目必填、两个勾选**写 0**（服务层不信任提交上来的勾选，一律改成 0——二期方案 5.6"不计税的款项不进应发、不计工会经费"）；选别的计税方式时名目为空、两个勾选按表单填的写。WP15 的验收加一例 |
| 3 | `pay.close_change_ratio` 在 `PayRuleSet` 里、由 `resolve` 取，缺省时 `resolve` 报错，整月算不出工资 | 采纳，选"没有版本时取参考值 0.10"这一支 | 3.3 的 `resolve` 加第二个例外（第一个是 `pay.holidays`），`close_check` 用的阈值取自同一个月 `resolve` 的结果；3.5 的那一行写明；WP3 的验收加一例。没有选"移出 `PayRuleSet`、另给取值函数"：领域分册已经把它放进 `PayRuleSet`、`RULES` 定成 16 个键，挪出去要它和存储与服务分册的 4.8 再改一轮，而两种做法对使用者没有区别（`calculate` 不读这个字段）。领域层要是更愿意挪出去，只要"缺了不报错、`close_check` 拿得到参考值"两条不变，算它模块内部的事 |
| 4 | WP0 写"截图和投递消息用 `src/win.rs` 里现成的函数、不新增 `unsafe`"，界面分册写"照搬 `autopilot.rs` 的投递鼠标消息"；可 `win.rs` 只有 `hwnd_of`、`capture_window`、`post_chars`，`autopilot.rs` 没有投递鼠标的代码 | 采纳，明确选"不投递鼠标消息" | 核对过：`spikes/p0-validation/src/win.rs` 全文 118 行，只有这三个函数（`:21`、`:32`、`:102`）；`autopilot.rs` 从 `:59` 起都是 `update(cx, ..)` 调应用的方法，自己不投递消息。WP0 加一段"截图怎么拍"：程序自己把页面置成目标状态（第 0 期自动巡航的驱动方式），再用现成的 `capture_window`；不给 `win.rs` 加函数、不新增 `unsafe`；"双击进入编辑"在真实窗口里的样子只能人工试，结论文档写明。顺带采纳界面分册说明 (3) 的另一半：`table_fit::host` 是 `hr-ui` 的 `pub(crate)` 函数（`crates/hr-ui/src/table_fit.rs:222`；`crates/hr-ui/src/lib.rs:14` 的 `mod table_fit;` 没有公开），验证工程也不依赖 `hr-ui`，WP0 查不了"共存"——改成"容器写法和一期同构"，真正的共存检查写进 WP22 的验收（`the_grid_gets_real_height_inside_table_fit_host`）。1.2 第 0 行、4.2、六、7.2 同步 |

**四个分册要总纲定的事项**

| 分册 | 事项 | 裁定 | 改在哪里 |
|---|---|---|---|
| 领域 5.2-15 | `pay.close_change_ratio` 缺版本时算不算缺参数 | 同意见 3 | 3.3、3.5、WP3 |
| 领域 5.2-16 | 公开"按属性求三项"的函数，免得 `calculate` 第 7 步和服务层装配 `history` 把同一个定义写两处 | 采纳，用它的签名 | 3.3 加 `payroll_run::tax_amounts(items, adjustments, amounts) -> Result<TaxPeriodAmounts, DomainError>`（按人、三个参数、返回一个三项），第 7 步写明用它；WP7、WP9 的验收各加一例。和存储与服务分册举的例子（`tax_amounts(&PeriodInput) -> Vec<…>`）不同：按人的写法才能拿一份快照里"一个人"的输入去调，正是服务层装配时要用的。服务层从快照取回一笔的数改成调它 |
| 领域 5.2-17 | `calculate` 第 7 步对调整记录的防呆，总纲只写了"单独计税"一条 | 采纳 | 3.3 第 7 步写全四条（单独计税；税款差额的计税方式和两个勾选；别的不计税记录的勾选；不计税没有名目），都进 `problems`、`field` 是 `adjustment`；WP7 的验收加一例。这是防坏快照和坏数据的，保存时的校验（3.6）照旧要有 |
| 领域（修订说明） | 五个编解码函数放在它的 1.2 而不是 1.3 | 不用改 | 内容和 3.3 一致，放在哪个小节不要紧；8.6 那一条标了"已做" |
| 服务 1 | `extra_deduction_cents` 的注释和 WP9 的验收要写明"这个人**计发**的那些笔（不计发的笔按 0 计）"，并把"不计发的人 `tax` 装配成零"写进去 | 采纳 | 3.3 `EmployeeTaxContext` 的注释（不计发的人装配成零的那五个值；同期前几笔里计发的才算认领过）；WP9 的验收加两例 |
| 服务 2 | 新增工资项目的编码前缀常量 `codes::pay_item::CUSTOM_PREFIX` 归谁 | 定：归 WP1，放在 `model.rs` 的 `codes` 模块里 | 3.2：`crates/hr-domain/src/model.rs:574` 是 `pub mod codes`，在里面加子模块 `pay_item`，值 `custom_`；路径才对得上、和一期 `codes::dict` 一样。它建议放 `pay_model.rs`，但 `codes` 模块不在那里（两个文件都归 WP1，不影响分工）。起法（三位流水号、取库里最大号加一、停用的也占号）写进 3.6 的签名注释和规矩；WP1、WP14 的验收各加一例 |
| 服务 3 | C24：税款差额让原月份的已预扣税额变成负数时怎么办（它问"要不要按 0 计"，请财务答复） | 定默认做法：不按 0 计，**保存时就拦** | 3.6：退还的税款差额不能超过原月份那个人的"存下的 R − 已登记的税款差额"，超过了拒绝保存并说清那个月实际扣了多少、最多还能退多少；1.4 的补充口径 C 加这一句并注明请财务确认。理由：按 0 计会把"差异不止出在那一个月"这种登记错误悄悄吞掉，以后和扣缴端对不上时查不出来；真要跨月更正，按月份分开登记就能做到。领域层 `tax_for_period` 对负数的检查（领域分册 2.9 第 1 步，`docs/phase2-dev/domain.md:566`）照旧当第二道。WP15 的验收加一例 |
| 服务 4 | C23：上个月还在编辑中时 `CloseCheck.previous` 照样给；`change_ratio` 写成百分数文字、保留一位小数 | 采纳，并给 `MonthTotals` 加 `status` | 3.6 的规矩和结构：`MonthTotals.status` 让界面写一句"上个月还没封账，数字还会变"；`change_ratio` 本来就是 `Option<String>`，注释写明格式 |
| 服务 5 | 对账工具没有对照表时工号按行序编；封账用一句固定的说明放过"没有扣缴端税额"；`StandardsImportRow`、`AgentTaxImportRow` 的字段由它定 | 都不改契约 | 三件都是它模块内部的事 |
| 界面 (2) | `next_period_defaults` 的"下一个月份"总纲写"最后一个**没作废**的月份的下一个月"，服务分册写"最后一个月份（含已作废的）加一个月" | 采纳服务分册的读法 | 3.6 的注释和规矩、WP10 的验收。按总纲原来的字面，最新月份刚作废时预填的就是那个作废月份，一点保存就被"同一个月只能建一次"拒绝（`pay_period.month` 唯一，含已作废的，3.1.4） |
| 界面 (3) | `table_fit::host` 在小验证里调不到；`win.rs` 没有投递鼠标的函数 | 同意见 4 | WP0、WP22、1.2、六、7.2 |
| 界面 8.1-27 | `PayLineView` 没有"是不是手工加入的"，界面认不出哪一行可以移出 | 采纳，用现成的枚举 | 3.6：`PayLineView.joined_by: JoinSource`（3.1.5 的 `rule` / `manual`，不另造布尔）；WP11 的验收加一条，WP21 按它判断 |
| 界面 8.1-28 | `save_tax_openings` 被拒时每条的 `field` 都是 `"tax_opening"`，界面指不到哪个人 | 采纳 | 3.6：`field` 放那个人的工号，文字前面带"某（工号）："（和 `save_adjustments` 一样）；WP13 的验收加一条 |
| 界面 8.1-29 | （不急）`close_check` ⑦ ⑧ 里"要先封的月份"只在文字里，做不出"直接切过去"的按钮 | 顺手采纳 | 3.6：`CloseCheck.must_close_first: Vec<PayMonth>`（⑦ ⑧ 涉及的月份，从小到大、去重）。界面上做不做"去封 ×× 月"的按钮仍由界面分册定（WP24 写的是"可以做"） |
| 交付 ① | 对账工具"重复月份、月份不连续时报错停下"建议写进 WP40 的验收 | 采纳 | WP40 的验收加一条 |
| 交付 ② | 8.6 给它的第三条写的是"封账演练 ⑥"，那一步在它那里是 ⑦ | 采纳，改正序号 | 8.6（⑥ 是"扣除记录起始月"那一步，内容本来就对得上） |

**要各分册跟着改的（第 2 轮；本文没有动它们的文件）**

- `docs/phase2-dev/service.md`：3.4"怎样从快照取回一笔的数"改成调 `payroll_run::tax_amounts(&快照输入的 items, &这个人的 adjustments, &存下的 amounts)`，它自己写的私有函数和测试 `tax_amounts_from_a_snapshot_match_what_calculate_computes`（第七节）改成盯"同一份快照，服务层取回的三项 = `calculate` 当时传给 `tax_for_period` 的本笔三项"；4.6 加"退还的税款差额不能超过原月份的已预扣税额"这一条校验和测试；4.8 的 `MonthTotals` 加 `status`、`CloseCheck` 加 `must_close_first`，阈值取自 `resolve` 的结果；4.4 `save_tax_openings` 的 `field` 改成工号；4.2 `payroll(month)` 的 `PayLineView` 加 `joined_by`。
- `docs/phase2-dev/domain.md`：2.3 的 `resolve` 加第二个例外和测试；2.10 第 7 步的四条防呆、1.2 的 `tax_amounts` 签名已经和总纲一致，不用改；5.2 第 11 条标"已采纳"（总纲 8.3，交付分册提的），第 15～17 条按上面的结论标；2.9 对负数的检查照旧。
- `docs/phase2-dev/ui.md`：4.1 把"照搬 `autopilot` 的投递鼠标消息"改成"程序自己置状态后截、不投递消息"；2.1.1 新建月份的预填说明改成"含已作废的最后一个月份加一个月"；2.1.6 按 `PayLineView.joined_by` 开放"移出名单"（它说的"单列一张手工加入的人的小表"可以做）；2.3.2 期初累计数被拒时按 `field`（工号）选中那个人；5.6 上个月还在编辑中时写一句，"去封 ×× 月"的按钮做不做它定；5.3 税款差额的金额超过原月份已预扣税额时显示服务层的拒绝文字。
- `docs/phase2-dev/delivery.md`：5.3 的 ⑦ 和 WP41 一致，不用改；封账演练里加一例"退还的金额超过原月份实际扣的税额时保存不了"是可选的。

### 8.8 交叉评审第 3 轮的裁定（第 3 轮修订新增）

评审的 1 条意见和四个分册第 3 轮修订说明里要总纲定或知悉的事项，逐条给结论。修订时同样没有运行任何构建或测试，没有改动本文以外的文件。工作包的依赖和可并行没有变。

**评审的 1 条意见**

| # | 意见 | 裁定 | 改在哪里、怎么改 |
|---|---|---|---|
| 1 | 3.3 第 7 步写"收入 = J + 不计入应发但计税的发放项"，`tax_amounts` 的说明和领域分册却限定"只看启用的手工项"；公式发放项（固定工资、预发绩效、固定发放额）的"计入应发"能关掉，关掉后它照进实发（第 10 步）却不进计税收入 | 采纳，选"`tax_amounts` 对所有启用的发放项一视同仁"这一支 | 核对过：3.1.1 的 `builtin` 一行只锁编码、种类、来源、公式，"是否计入应发"可改；领域分册第 5 步的 J 本来就按这三个公式发放项"自己的是否计入应发属性"算（`docs/phase2-dev/domain.md:676`），第 10 步的实发也写的是"不计入应发的发放项"（`:716`），只有第 7 步和 `tax_amounts` 限定"手工"（`:688`、`:335`、`:700`）。3.3 的 `tax_amounts` 说明和第 7 步改成"只看启用的项目，公式、薪酬标准、手工三种来源一视同仁——计税只看'计入应发'和'计税属性'，不看来源"，专项扣除、其他扣除两处同样去掉"手工"的限定；3.4 加一条说明；WP7 的验收加一例。**没有选"禁止关掉公式发放项的计入应发"**：①它限掉了使用者的一种做法（把某一项从应发合计里挪出去、照发照计税），而界面分册 2.4.4 的四个属性本来就是都可改的；②它堵不全——薪酬标准带来的"年度薪酬"本来就不计入应发，"带公式的不能关"管不到它，第 7 步的字面和 `tax_amounts` 还是两套；③"计税只看属性、不看来源"是一句记得住的规矩，按来源分情况的规矩要靠注释才看得懂。代价：`calculate` 对"不计入应发、计税属性却是'与计税无关'"的公式发放项不报错——这是合法的组合（照发不计税），所以 3.4 提醒关"计入应发"时要一起看计税属性，界面分册 2.4.4 给一句提示（8.8 末尾） |

**四个分册要总纲定或知悉的事项**

| 分册 | 事项 | 裁定 | 改在哪里 |
|---|---|---|---|
| 领域 | `resolve` 写成四个分支，比总纲多出"`pay.month_paid_days` 按折算方式可缺" | 采纳，写进契约的说明 | 3.3 `resolve` 的说明从"例外两个"改成三个，`resolved_versions` 的注释同步。它说这一支原来就有、不是新增的例外——对，3.5 的说明一直写着"只在 `paid_days` 下用到"，只是 3.3 的说明没提 |
| 服务 | `save_tax_openings`：个税参数没设置时，"不调 `check_opening`"会连三条 Err 一起放过（负数、错年度的期初数能存库）；它改成用参考值拼参数照样调 | 采纳它的做法，契约的原话改正 | 3.6 的注释改成：只取 `tax.basic_deduction`、`tax.withholding_table` 两个键，不走 `resolve`；那一期取不到时用 `pay_rule::default_value` 的参考值拼 `TaxParams` 照样调，三条 Err 照拦，"比按累计收入算出来的还多"那条提醒按参考值算并在文字后面注明。它指出契约原话没说圆——成立：`check_opening` 的签名要 `&TaxParams`，三条 Err 和那条提醒在同一个函数里，"跳过那条提醒"做不到"不调它"。**没有选"领域层把签名改成 `Option<&TaxParams>`"**：那要改领域层的签名、测试和两处说明，换来的只是提醒不按参考值算；参考值算出来的提醒带着"按参考的个税参数算的"的后缀，使用者看得出该不该信。WP13 的验收加一例 |
| 服务 | 新定的默认做法五条（请评审过目）：①"变化大"按取整后的一位小数百分数和阈值比；②`must_close_first` 是第 8、9 条成立的每个月份各一条原因、去重后按工资月份排；③`calculate` 返回 `Err` 时 `close_check` 也拦住（`field` 是 `close`）；④`save_adjustments` 里同一个人出现两行直接拒；⑤退还上限因为坏数据小于 0 时按 0.00 说 | 五条都采纳 | 3.6 的 `close_check` 规矩（③）、`TotalChangeRow` 的注释（①）、`save_adjustment(s)` 的规矩（④⑤）；②和第 2 轮定的 `must_close_first` 一致；WP15、WP17 的验收加例 |
| 界面 | "去封 ×× 月"的按钮做了（总纲写的是"做不做由界面分册定"） | 认可 | WP24 的验收改成"做" |
| 界面 | 阈值文字现在由界面从 `pay_rules()` 自己推（生效月份不晚于本月的最后一版，没有版本用参考值），问总纲愿不愿意在 `CloseCheck` 里直接带一个 | 采纳：`CloseCheck.change_threshold: Option<String>` | 3.6 的结构和规矩、WP17、WP24 的验收。理由：取值规则服务层判"变化大"时已经用了一遍，界面再推一遍就是同一个规则写两处（`AGENTS.md` 第 3 节"相同逻辑出现两次即提取"），显示的阈值和实际用的阈值也成了两个来源；它现在把 `value_text` 原样写进句子（`0.10`），而旁边的变化比例是百分数——同一个框里两种写法，用服务层按 `change_ratio` 的格式化函数给的 `10.0%` 更一致。界面分册 5.6 和 6.2 的用例要改成用这个字段 |
| 界面 | 6.5 主程序的截图脚本照旧只投递鼠标消息 | 不用改 | 和 WP0"小验证不投递"是两回事，第六节里已经分开写 |
| 交付 | 对账工具的命令行改成 `文件=工资月份[:税款所属期]`，加"认人"的规则；要存储与服务分册 4.12 跟着改 | 采纳，WP40 跟齐 | WP40 的做完的样子和验收。存储与服务分册 4.12 的步骤 1、步骤 4 和测试清单还要按交付分册 5.2.2 改（它这一轮只对齐了文件格式） |
| 交付 | 新定的两处技术做法：规则里没有发薪日时计划发放日期用工资月份下一个月的 1 日；给的税款所属期比前一个工资月份的还早时报错停下 | 知悉，接受 | 写进 WP40 的做完的样子。**一句提醒，给交付分册 5.2.2**：规则里没有发薪日、命令行又没写税款所属期时，带出来的税款所属期是按"下一个月的 1 日"算的——等于默认"次月发"。这种情况报告首页不能只写"按规则带出"，要写明"没有发薪规则、按次月带出"，或者要求这种情况必须在命令行上写税款所属期 |
| 交付 | WP40 验收里的节号 5.2.3 应为 5.2.2 | 采纳，改正 | WP40 的验收 |

**要各分册跟着改的（第 3 轮；本文没有动它们的文件）**

- `docs/phase2-dev/domain.md`：2.10 第 7 步第 2 条的三处"手工"（收入里的"手工发放项"、专项扣除和其他扣除里的"手工扣款项"）、1.2 里 `tax_amounts` 注释的"只看启用的手工项"、2.10 末尾那段 `tax_amounts` 的说明，都改成"所有启用的项目，不看来源"；`tax_amounts_match_what_step_7_uses` 加一例"公式发放项不计入应发、计税属性是计入应税收入"；1.3、3.1 里"参数还没设置时服务层不调它"改成"服务层用参考值拼参数照样调"（3.6 的新说法）。
- `docs/phase2-dev/service.md`：4.8 的 `CloseCheck` 加 `change_threshold`（和 `change_ratio` 用同一个格式化函数；`calculate` 返回 `Err` 时是 `None`），3.6 的填法说明同步；4.12 的步骤 1、步骤 4 和测试清单按交付分册 5.2.2 改（命令行带可选的税款所属期、认人规则、"命令行给了税款所属期"的用例）。其余它这一轮已经做了。
- `docs/phase2-dev/ui.md`：5.6 的阈值文字改成直接用 `CloseCheck.change_threshold`（删掉从 `pay_rules()` 推的那一段），6.2 的 `notable_changes_are_flagged_the_same_way_as_the_service_says` 改断言；2.4.4 对"不计入应发、计税属性是与计税无关"的发放项给一句提示（这一项照发不计税），保存时不拦；5.3 税款差额的拒绝文字用 4.6 第 6 条的整句、2.3.2 的提醒文字要放得下带"按参考的个税参数算的"后缀的那一句（存储与服务分册提的两条提醒，转给它）。
- `docs/phase2-dev/delivery.md`：5.2.2 的"按规则带出"在"没有发薪规则"时要写明是按次月带出（上面那句提醒）；其余不用改。

## 分册索引

本文之后由四位设计师接着写四个分册，都放在 `docs/phase2-dev/` 下。分册只写自己那一层的细节；契约（第三章）要改，先改本文。四个分册在交叉评审第 1 轮之后各自修订过（总纲 8.6 列的是那一轮要它们改的）；总纲第 2 轮又改了契约，各分册照 8.7 的末尾回改过一轮；总纲第 3 轮的改动在 8.8 的末尾，各分册还要照着回改一遍。

| 分册 | 写什么 |
|---|---|
| `docs/phase2-dev/domain.md`（领域计算） | WP1、WP3、WP5～WP8 的详细设计：`hr-domain` 六个模块的内部结构、每个公式的算法步骤和取整位置、全部单元测试的用例清单（含期望值）、快照样例、追加包"奖金单独计税"的算法（视问题 2）。 |
| `docs/phase2-dev/service.md`（存储与服务） | WP2、WP4、WP9～WP19、WP33、WP37、WP38、WP40 的详细设计：004 的 SQL 与触发器、`repo/pay.rs` 的函数清单、输入装配的取数步骤、每个用例的事务边界和校验、导入文件的格式、导出的版式；演示数据**怎么写进库**（走 `_in` 主体，WP39）。 |
| `docs/phase2-dev/ui.md`（界面） | WP0、WP20～WP32、WP34、WP35、WP36 的详细设计：可编辑表格的两种做法（就地编辑、弹出小表格窗口）各自的版面和限制——小验证在 `spikes/p0-validation` 里做；每个页面的版面与元素编号、对话框、无头测试的写法（各对话框的叠画测试写在本包的测试文件里）、截图清单。 |
| `docs/phase2-dev/delivery.md`（导出、演示数据、测试与文档） | WP39、WP41、WP42 的详细设计：演示数据的**清单和数值**（服务分册只写怎么写进库）、封账演练的测试步骤、对账工具的用法与报告格式（三个可选输入、连续多个月）、验收记录的模板、给使用者的人工试跑建议。 |
