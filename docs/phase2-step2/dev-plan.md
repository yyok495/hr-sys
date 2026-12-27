# HR_SYS 二期第 2 步「社保公积金」—— 精简开发方案

> 依据：`docs/phase2-plan.md` 3.3、3.4、5.5、5.6、7.3、第 8 章"第 2 步"、第 10 章问题 5、6、7、13、23；
> 使用者 2026-12-25 的五条答复与昆明公开数据（`docs/phase2-step2/kunming-reference.md`，下称"昆明参考"）；
> 第 1 步开发方案（`docs/phase2-dev-plan.md` 1.1～1.6，下称"总纲"）和它的四个分册
> （`docs/phase2-dev/domain.md`、`service.md`、`ui.md`、`delivery.md`）。
> 本方案只写"共享的契约 + 工作包 + 验收"，实现细节由施工者读代码；引用现有代码都带 `文件:行号`，
> 核实不到的写"未核实"。写作日期 2026-12-26，行号对应当天的工作区。

> **变更记录（2026-12-27，使用者定）：公积金下限不再分档。** 本册原来把公积金下限按昆明的三个区类分三档存、另有一个参数选"本单位用哪一档"，只对得上昆明。现在 `social.hpf_bounds` 只存上限加**本单位的一个下限**（写法同 `social.base_bounds`），`social.hpf_district` 不再登记，社保键从十个变成九个。本册里凡是写"档位 / 三档 / `social.hpf_district` / `HpfBounds`"的地方（0.1 第 3 条、0.3 第 5 条、1.2 的代码草图和参数表、S8、4.3 第 9 条）都以此为准；参数表的两行已经改过来，其余保留原样当历史。旧库（v0.1.0）里的记录打开时不删不改写、照旧读得出来；之后在页面上怎么保存、测试盯了哪些路径，见 `acceptance.md` 第 13 节。

## 〇、本步管什么、依据什么

### 0.1 范围（照二期方案 3.3、3.4、第 8 章"第 2 步"）

**做**：

1. 参保信息：每人每个险种"本单位缴 / 其他单位缴 / 不缴"，加起止月份；参保机构不按人维护（照主会话定的简化）。
2. 缴费基数：每人每个险种一条带起止月份的基数；批量调整；"上年度月平均应发"作参考值。
3. 缴费比例与上下限：各险种的单位比例、个人比例、基数上下限、固定加项（大病医疗个人 1 元/月、单位固定金额），
   全部带生效日期；公积金下限分区存"本单位用哪一档"。
4. 六项代扣（工资表 K～P）改为按基数和比例自动算；手工填数只作为个别情况的覆盖并留痕。
5. 当月没有工资可扣的人（内退生活费不够扣、借调、停薪留职）：个人部分记成欠款、下月自动补扣、单位垫付（答复⑤）。
6. 按人按险种的缴费明细表导出。
7. 快照与复算的扩展：自动算出来的代扣进快照、能复算；第 1 步已封账月份的旧快照照旧能复算（0.5）。

**不做**（二期方案 3.3 定的"以后再说 / 不做"，本步不开口子）：社保申报明细的导入比对（第 4 步或以后）、
补扣缴专用页面（用一次性发放与补差覆盖）、企业年金、商业保险、支付申请表、参保机构按人维护、
参保信息与基数的文件导入（批量调整先覆盖基数这一种）。

### 0.2 已定口径和默认口径

五条答复（昆明参考第 1 节）是**已定口径**。其余按二期方案的建议做，尽量做成带生效日期的参数或属性
（总纲 1.4 的三档说法：改数据 / 改模块 / 推翻设计）。

| # | 事项 | 按什么做 | 答复了没有 | 答复不同时要改什么 |
|---|---|---|---|---|
| 1 | 基数、比例、上下限、社保年度 | 系统带一份昆明公开数据当参考值（"按现行政策填入"），正式库由使用人员据实录入；年度换挡靠生效日期表达，不写死"几月换挡" | 答复① | 参考值换数：改数据。年度规则和假设差得远（比如养老也按 9 月换挡）：仍是改数据——代码里没有"社保年度"这个概念，只有每条记录自己的生效月份 |
| 2 | 取整方式 | 做成配置项——用工资项目上已有的 `rounding` 属性（昆明参考第 6 节同此意见），不另加参数、不另加页面 | 答复② | 想按险种统一控制取整：改模块（预置项目的 `rounding` 初值在 `crates/hr-app/src/seed.rs:723-764`） |
| 3 | 其他单位代缴的养老、失业 | 不能在本单位个税前扣除：这两项的计税属性维持"与计税无关"（`crates/hr-app/src/seed.rs:727-744` 现状） | 答复③ | 改数据（把这两项的 `tax_attribute` 改成"税前扣除的三险一金"） |
| 4 | 1 元大病 | 每月另加：大病是独立项目、独立公式槽，个人金额来自参数的固定加项，不并进医疗的基数计算 | 答复④ | 单位部分也另加（昆明口径单位 37.7 元/月，现行标准未核实）：参数里已有 `unit` 一栏，改数据 |
| 5 | 当月没有工资可扣的人 | 社保照常缴、缴费明细里个人部分是全额；够扣的就扣，不够的差额记成他名下的欠款，以后月份自动补扣、扣完为止，不够的钱单位垫付，垫付金额和未还余额在界面和导出可见 | 答复⑤（主会话的理解**待使用者确认**，见 0.3） | 见 0.3 假设 1 的各分支 |
| 6 | 参保信息的形态 | 每人每险种：本单位缴 / 其他单位缴 / 不缴 + 起止月份；参保机构不按人维护 | 未答复，按主会话倾向 | 要按人记参保机构：改模块（`social_enrollment` 加一列，追加迁移） |
| 7 | 其他单位代缴的人本单位不扣 | 参保状态是"其他单位缴"的险种，本单位对应的 K/M 格不出数（不自动扣）；L/N 两项维持手工录入、属性不变 | 未答复，按主会话倾向 | L/N 也要自动算（金额 = 基数 × 个人比例，只是记在 L/N）：改模块（公式槽映射改成两项） |
| 8 | L/N 是否仍从工资里扣 | 维持第 1 步现状：两项都勾"计入社保合计"，录了数就从实发里扣（`crates/hr-app/src/seed.rs:727-745`） | 未答复 | 使用者认为不该扣：改数据（把两项的 `in_social_total` 取消勾选） |
| 9 | 基数怎么来 | 使用者登记（含批量调整），系统算"上年度月平均应发"显示在旁边，采不采用由使用者定（二期方案 5.5） | 未答复，按建议 | 要从 Excel 批量导入基数：追加一个导入用例（照薪酬标准批量导入的做法），改模块 |
| 10 | 月中入职 / 离职当月的社保 | 不折算：参保起始月 ≤ 缴费月份就整月缴、整月扣（社保按月，不按天） | 未答复 | 要按天折算：改模块（`social.rs` 的计算函数加天数参数） |
| 11 | 没有基数的人 | 参保状态"本单位缴"但查不到该月基数：这个人算不出来、进"算不出来"清单（漏扣比多扣难查，不按 0） | 未答复 | 按 0 处理：改模块（`compute_line` 里一处判断） |
| 12 | 单位部分的取整 | 保留到分、四舍五入，不做参数（取整参数管的是个人代扣，单位部分只在缴费明细表出现） | 未答复 | 要做成参数：改模块（加一个键） |
| 13 | 工伤、生育 | 参保信息、基数、单位比例照录（缴费明细表要用）；个人不缴，不出现在 K～P；生育在昆明已并入医保，参考值给 0 并在说明里注明拆分未核实 | 未答复 | 不做生育 / 工伤的参保行：改模块（险种清单收窄） |
| 14 | 缴费明细表的版式 | 先出一张长表（每人每险种一行），宽表等使用者看过样再定 | 未核实（无样表） | 拿到样表：改模块（导出的列） |
| 15 | 自动计算从什么时候开始 | **由使用者显式启用**：程序升级、数据升级都不改变六项代扣的录入方式；参保、基数、参数录好之后在"缴费参数"页点"启用自动计算"才切成按基数和比例算（0.5、1.4.1） | 未答复（主会话的设计决定，2026-12-26） | 要一升级就自动切换：改模块（去掉启用这一步，由迁移切换） |

### 0.3 待使用者确认的假设（单列；都已在方案里按假设落地，答复来了改数据或改一个工作包）

1. **答复⑤的理解**（昆明参考第 1 节末尾已向使用者说明、未提异议）：这个人当月社保照常缴；
   缴费明细里个人部分是全额；工资表 K～P 格显示的也是全额（应扣），实发因此为负是"垫付"的直观体现；
   差额自动记欠款，下月起从工资自动补扣、扣完为止；单位垫付的钱就是未还余额。
   分支：(a) 使用者要 K～P 只显示实扣、缴费明细另算全额——改模块（S4 的差额判定挪到算薪前）；
   (b) 不要自动补扣、每月人工确认——改模块（自动生成补扣改为草稿清单）；
   (c) 生活费要保底（扣到剩多少为止）——改模块（补扣上限加一个参数）。
2. 补扣以"实发不为负"为上限：每月补扣额 = min(欠款余额, 本月补扣前实发)；不够的下月再补。
3. 欠款只自动认定"社保造成的负实发"：扣掉社保个人部分之前实发 ≥ 0、扣完之后为负的行才自动记欠款；
   社保之外的原因（考勤扣款等）造成的负实发照旧走"填手工说明或记欠扣补差"
   （提示文字在 `crates/hr-domain/src/payroll_run.rs:52-53`，本步不改它的语义）。
4. "上年度月平均应发"的口径：上一年度各已封账工资月份此人应发工资（J）合计 ÷ 他当年的计发月数（有数的月份），
   界面同时显示合计和月数；社保局的官方口径（比如 ÷12）请使用者与经办机构核对。
5. 公积金下限的参考值取一类区（昆明主城区）的数；本单位实际属哪一类区、实际执行的公积金比例、工伤行业费率，未核实，由使用者录。（2026-12-27 起不分档，见卷首的变更记录。）

### 0.4 名词与现成机制速查（施工者先看这张表，避免造重复的轮子）

三种月份的分工（二期方案 5.8 的定义，本步照用）：

| 名词 | 是什么 | 本步谁用它 |
|---|---|---|
| 工资月份 | 劳动对应的月份（`PayMonth`，`pay_model.rs:1105`） | 社保参数的归期 = 缴费月份 = 它；缴费基数、参保信息的起止按它比 |
| 税款所属期 | 钱实际发出去的那个月（`TaxPeriod`） | 本步不碰——个税的累计照旧 |
| 缴费月份 | 社保对应的月份，默认等于工资月份 | 1.3 的参数、1.4.2 的参保 / 基数取值 |

第 1 步已有、本步直接复用的机制（都不另起一套）：

| 机制 | 现在的样子 | 本步怎么用 |
|---|---|---|
| 带生效日期的参数 | `pay_rule` 表 + `RULES` 登记 + `resolve` 按归期取值（1.2） | 社保键直接登记进去，归期新增"缴费月份"一种 |
| 公式槽 | `PayFormula` 十个槽、每槽一个启用项目（`pay_model.rs:183-258`） | 加五个社保槽，可选、映射固定 |
| 手工覆盖计算格 | R 的"按扣缴端的数改"：`origin = Override` + 系统数保留 + 恢复系统数（1.4.3） | 五个社保槽照同一套，入口换成"改为手工数 + 原因" |
| 缺参数不炸 | 缺参数时手工项照存、公式格不写、页面亮"结果不是最新的"（`entries.rs:14-17`） | 社保键缺版本走同一行为，第 4.5 步把人列进"算不出来" |
| 实发为负的提醒与拦阻 | 计算 → 提醒（`WarningKind::NegativeNet`）→ `close_check` 第 ⑥ 条拦住 | 社保造成的负实发自动记欠款后不再拦，其余照旧（1.4.4） |
| 补差（补发补扣） | `pay_adjustment` + 三种计税方式 + 不计税名目"补扣欠扣"（`pay_model.rs:618-742`） | 欠款的补扣就是它的一种自动登记（1.4.4） |
| 快照与复算 | 封账存全量输入，`replay` 逐项比（1.2 第 5 条） | 输入结构加 `social` 字段，机制不动 |
| 名单与"本月是否计发" | `pay_member`（`pay_model.rs:912-941`） | 欠款按它判定"谁当月没有工资可扣" |

### 0.5 一句关键话的核实：第 1 步说"只换 source 和公式，表结构不用动"

总纲 1.3（`docs/phase2-dev-plan.md:51`）：*"六项代扣从'手工录入'切成'按基数和比例算'——本文把代扣项目做成普通的
'手工项'，第 2 步只换它们的 `source` 和公式，表结构不用动"*。

**基本成立，但不是零改动**。读代码核实的结论：

- 成立的部分：`pay_item`、`pay_entry`、`pay_member`、`pay_period`、`pay_rule`、`pay_snapshot` 六张表一列都不用改
  （表结构见 `crates/hr-storage/migrations/004_payroll.sql:11-68`、`:95-194`、`:251-265`）；
  六个项目改成公式项走的是数据（`PayItem.source` / `formula`，结构在 `crates/hr-domain/src/pay_model.rs:783-817`）。
- 不成立的部分（本步要做的额外改动）：
  1. **预置项目改成公式项，不由迁移做，由使用者显式启用**（2026-12-26 主会话审阅时改掉的原设计——
     原本要在迁移 005 里 `UPDATE pay_item`）：五个项目的 `source` / `formula` 在迁移里不动、种子
     （`crates/hr-app/src/seed.rs:723-764`）也不动，升级之后库还是第 1 步的样子，K～P 照旧手工录入；
     参保、基数、参数录好之后，使用者在"缴费参数"页点"启用自动计算"，新用例 `enable_social_auto`
     （1.4.1）才把五个项目改成公式项。理由有三条：① 升级不改变现有月份的行为——不启用的库永远是第 1 步的
     做法，社保在系统外办的单位照样能封账，不会一升级就人人"算不出来"；② 现有测试里往 K～P 录手工数的
     铺垫不用改，受影响的测试少一大半；③ 启用前可以先把参保、基数、参数录完核对好，切换的时点由使用者掌握。
     引擎两条路都要会走（不启用 = 手工项，启用 = 公式项），旧快照的复算本来就靠手工那条路（1.2 第 5 条）。
  2. **要三张新表**（参保信息、缴费基数、欠款台账）和 `pay_adjustment` 的一个追加列（1.1）。
  3. **快照文档的 JSON 结构要扩展**（输入里带参保、基数；输入结构在
     `crates/hr-domain/src/payroll_run.rs:60-109`）——表不动，`document_json` 内容变；
     `SNAPSHOT_FORMAT` 保持 1 不升级，靠 `serde(default)` 兼容旧快照（1.2 第 5 条）。

## 一、数据与契约

### 1.1 数据库：迁移 005（`crates/hr-storage/migrations/005_social.sql`）

登记方式照旧：追加进 `MIGRATIONS`（现在是 1～4，`crates/hr-storage/src/migrate.rs:12-17`）；
迁移前自动备份沿用（总纲 2.5）；**只建新表、加索引、建触发器、追加一列，不动任何旧数据**（预置项目不改，见 0.5）。

新表三张（前两名的表名照二期方案 5.8 的暂名 `social_enrollment`、`social_base`，欠款台账是本步新提出的）：

**`social_enrollment` 参保信息**——一人一险种可有多段，段不重叠：

| 列 | 类型 | 说明 |
|---|---|---|
| id | INTEGER PRIMARY KEY | |
| employee_id | INTEGER NOT NULL REFERENCES employee(id) | |
| kind | TEXT NOT NULL | 险种编码（1.2 的 `SocialKind`）：pension / medical / unemployment / maternity / injury / hpf |
| status | TEXT NOT NULL | own / other_unit / none |
| start_month | TEXT NOT NULL | 起始缴费月份 `YYYY-MM`（按缴费月份取值，二期方案 5.8） |
| end_month | TEXT | 截止月份（含）；空 = 一直有效（同 `salary_standard` 的写法，`004_payroll.sql:70-92`） |
| note | TEXT NOT NULL DEFAULT '' | |
| voided | INTEGER NOT NULL DEFAULT 0 | 作废标记，不物理删除（红线 2） |
| created_at / updated_at / created_by / updated_by | TEXT | 同 004 各表 |

索引：`(employee_id, kind, start_month)` 唯一；`employee_id` 单列索引。

**`social_base` 缴费基数**——结构和 `social_enrollment` 同构：`employee_id`、`kind`、
`base_cents INTEGER NOT NULL`（整数"分"，红线 6）、`start_month`、`end_month`、`note`、`voided`、四个时间戳列；
索引和唯一约束同上。同一个人同一险种两段重叠由服务层拦（照 `payroll::check_segments` 的做法与文字，
`crates/hr-domain/src/payroll.rs:51`）。

**`social_arrears` 欠款台账**——记"产生"和"手工收回"（不走工资的那种），"通过工资的补扣"复用 `pay_adjustment`
（1.4.4 说明理由。2026-12-26 S3 核对时改：原先写"只记产生"，手工收回落成挂在这个月工资上的补差记录并重算，
和用例定的用途"不从工资扣"相反——职工交了现金、当月实发还会再少一次；通过工资补扣本来就有"一次性发放与补差"这个入口）：

| 列 | 类型 | 说明 |
|---|---|---|
| id | INTEGER PRIMARY KEY | |
| employee_id | INTEGER NOT NULL REFERENCES employee(id) | |
| period_id | INTEGER NOT NULL REFERENCES pay_period(id) | 欠款产生在哪个工资月份 |
| amount_cents | INTEGER NOT NULL CHECK (amount_cents <> 0) | 带符号：正数是产生的欠款，负数是手工收回 |
| source | TEXT NOT NULL | auto（计算时自动记，永远是正数）/ manual（手工登记的产生或收回） |
| reason | TEXT NOT NULL | 必填；自动记的写"YYYY-MM 社保个人部分工资不够扣" |
| voided / void_reason | INTEGER / TEXT | 登记错了可作废；作废要原因 |
| created_at / updated_at / created_by / updated_by | TEXT | |

索引：`employee_id`、`period_id`。

**对 004 已有表的改动（只有一条，有先例）**：

1. `pay_adjustment` 追加一列 `auto INTEGER NOT NULL DEFAULT 0`（自动生成的"补扣欠款"记录标 1，
   重算时程序逐人更新这种记录、不再需要的作废，不物理删除（红线 2，见 1.4.4）；使用者手工登记的补差永远是 0）。追加列有 002 迁移的先例（员工照片）。

预置项目（五个计算项和 L / N 两项）在迁移里**一个都不改**（0.5 第 1 条）：切换成公式项是使用者点"启用自动计算"
时由 `enable_social_auto` 做的事（1.4.1），种子清单照旧。S1 和 S2 仍然同批合入：S1 的领域层认得五个槽，
S2 的仓储读写三张新表，服务层（S3 起）两边都要用；只是不再有"枚举认不出存库文字"的那种半截状态。

**触发器（已封账月份不能改，延伸到新表）**——照 004 的现成写法（`004_payroll.sql:270-324`，
`WHEN EXISTS (… status <> 'open') → RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改')`）：

- `social_arrears` 三只（INSERT / UPDATE / DELETE 按 `period_id` 查 `pay_period.status`）——欠款是计算结果，
  封账后随工资表一起冻结；作废封账月份的欠款行因此也被拦，更正走之后月份的手工收回。
- `social_enrollment`、`social_base` **不建触发器**：它们是主数据的日期段，按二期方案 5.6"封账只锁结果、不锁输入"，
  新段可以起始于已封账月份，已封账月份不重算、靠快照复算（0.2 第 9 条、总纲 2.7）。
- `pay_adjustment` 的三只已有，`auto` 列不改变它们的覆盖面（触发器在行上，不挑列）。

### 1.2 领域模型（`hr-domain`）

**新文件 `crates/hr-domain/src/social.rs`**——险种、参保语义、社保参数的解析和"一个人一个月的个人部分"计算。
三张新表的记录结构（`SocialEnrollment` / `SocialBase` / `SocialArrears`，字段照 1.1 的列）放 `pay_model.rs`，
和现有十张表的结构体同处（`crates/hr-domain/src/pay_model.rs:783-1046` 的布局）；
编号类型 `SocialEnrollmentId` / `SocialBaseId` / `SocialArrearsId` 用转出来的 `define_id!` 定义在 `pay_model.rs`
（宏转出见 `crates/hr-domain/src/model.rs:759`）。

枚举与编码（命名照 `pay_model.rs` 现有风格：`ALL` 常量 + `as_str` / `from_text` / `label`，
`#[serde(rename_all = "snake_case")]`，存库文字即字典编码的先例见 `PayItemKind`，`pay_model.rs:89-135`）：

- `SocialKind { Pension, Medical, Unemployment, Maternity, Injury, Hpf }`，存库文字
  `pension / medical / unemployment / maternity / injury / hpf`。**不做字典**：险种集合是法定的六项，
  不开放增删（与二期方案 6.1"预留社保险种字典"的差别记在这里，要字典时改模块）。
- `EnrollStatus { Own, OtherUnit, None }`，存库文字 `own / other_unit / none`，
  界面名称"本单位缴 / 其他单位缴 / 不缴"。

**公式槽扩展（`crates/hr-domain/src/pay_model.rs:186-258`）**——`PayFormula` 新增五个槽，排在 `SocialTotal` 之前；
槽 → 项目 → 险种的对应是固定的（和"槽的含义固定"同一原则，`pay_model.rs:183`）：

| 新槽 | 含义 | 对应预置项目（`codes::pay_item`，`pay_model.rs:1395-1463`） | 计算用的险种 |
|---|---|---|---|
| `SocialPension` | 养老个人部分：基数 × 个人比例 | `social_pension`（K 列） | pension |
| `SocialUnemployment` | 失业个人部分 | `social_unemployment`（M 列） | unemployment |
| `SocialMedical` | 医疗个人部分 | `social_medical`（O 列主体） | medical |
| `SocialCriticalIllness` | 大病医疗固定加项：每人每月固定金额 | `social_critical_illness`（并入 O 列） | —（不用基数） |
| `SocialHpf` | 公积金个人部分 | `social_hpf`（P 列） | hpf |

`PayFormula::ALL` 从 10 项变 15 项；**整月检查的"槽必须齐"循环改用新的 `PayFormula::REQUIRED`（原来的 10 项）**
（现在是 `for formula in PayFormula::ALL`，`crates/hr-domain/src/payroll_run.rs:365-373`）——这是旧快照能复算的
关键之一：第 1 步封账月份的快照里，K～P 还是手工项、没有这五个槽，完整性检查若扩成 15 项，旧快照直接报
"缺少公式"算不了。五个新槽是**可选槽**：存在且启用就参与计算；"同一个槽有两个启用项目"的查重照旧
（`payroll_run.rs:345-353`），`items.rs` 页面的公式下拉自然多出五项，同样受"每槽一个启用项目"约束。
五个项目带公式之后即成"程序依赖的预置项目"：不能停用、编码 / 种类 / 来源 / 公式锁定
（`PayItem` 的约定，`pay_model.rs:813-814`；第 1 步它们靠"手工项 + builtin"锁定，改法同源），
名称、顺序、取整、导出列、属性仍可改；界面和存储与服务分册 4.5 的既有拦法一致，不用新代码。

**输入扩展（`crates/hr-domain/src/payroll_run.rs:75-109`）**——`EmployeePayInput` 追加一个字段
（`#[serde(default)]`，旧快照读出空数组）：

```rust
/// 这个缴费月份的参保与基数（服务层按缴费月份取好；一险种至多一条）。
#[serde(default)]
pub social: Vec<SocialContribution>,
```

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialContribution {
    /// 险种编码（`SocialKind` 的存库文字）。
    pub kind: String,
    /// 参保状态（`EnrollStatus` 的存库文字）。
    pub status: String,
    /// 该险种本缴费月份的基数（截断前的登记值）；没有登记为 `None`。
    pub base_cents: Option<i64>,
}
```

**参数（`crates/hr-domain/src/pay_rule.rs`）**——社保参数照总纲 2.4 的同一套机制放进 `RULES`：

- `RuleScope` 新增 `Contribution`（缴费月份；现值只有 `PayMonth`、`TaxPeriod` 两种，`pay_rule.rs:80-85`；
  总纲 2.4 明说"社保参数按缴费月份，第 2 步再加这种归期"）。`month_of`（`pay_rule.rs:671-676`）把它映射到
  工资月份——缴费月份默认等于工资月份（二期方案 5.8），以后要支持"缴费月份 ≠ 工资月份"再扩展。
- 新键的解析 / 回写函数（`parse_social_rates` / `format_social_rates`、`parse_social_bounds` / `format_social_bounds`、
  `parse_critical_illness` / `format_critical_illness`）和"取好装成类型"的 `SocialParams` 放 `social.rs`；
  `PayRuleSet` 追加 `pub social: Option<SocialParams>`（`PayRuleSet` 在 `pay_rule.rs:421-438`；
  `Option` 是旧快照兼容的另一半，见第 5 条）。
- 取值规则：`is_for_calculation`（`pay_rule.rs:679-684`）**不含**社保键——`resolve`（`pay_rule.rs:760-810`）
  对社保键单独走两分支：一个版本都没有 → `None`（同 `pay.holidays`、`pay.close_change_ratio` 的先例，
  `missing_is_allowed`，`pay_rule.rs:688-702`）；有版本但值不对 → 整月报错（`field` 是键）。
  `resolved_versions`（`pay_rule.rs:817-831`）只把真有的社保键带进版本表——社保参数改动后，
  编辑中月份会像其他参数一样亮"结果不是最新的"。
- 缺参数的错误文案指向"缴费参数"页而不是工资规则页（现文案"请到工资规则里填入并核对"写死在
  `calculation_versions`，`pay_rule.rs:723-727`；`RuleSpec` 加一个指路字段或按键分支，施工时定）。

**`SocialParams` 与计算函数（`social.rs`；全部纯函数，整数"分" + `rust_decimal::Decimal`，禁止 f32/f64，红线 6）**：

```rust
/// 算一个缴费月份要用的社保参数（由 pay_rule::resolve 装进 PayRuleSet.social）。
pub struct SocialParams {
    /// 每个险种的单位比例、个人比例（键是 SocialKind 的存库文字； maternity / injury 只有单位栏有用）。
    pub rates: BTreeMap<String, KindRates>,      // KindRates { unit: Decimal, person: Decimal }
    /// 四个社保险种共用的基数上下限（云南口径，昆明参考第 2 节）。
    pub insurance_bounds: Bounds,                // Bounds { lower_cents: i64, upper_cents: i64 }
    /// 公积金的上下限：三个档位的下限都带着，用哪一档由 social.hpf_district 决定。
    pub hpf_bounds: HpfBounds,                   // { upper_cents, lower_class1/2/3: i64 }
    /// 本单位公积金下限用哪一档（social.hpf_district 的取值）。
    pub hpf_district: HpfDistrict,               // Class1 / Class2 / Class3
    /// 大病医疗的固定加项：个人、单位（单位侧只进缴费明细）。
    pub critical_illness: CriticalIllness,       // { unit_cents: i64, person_cents: i64 }
}

pub fn bounds_of(params: &SocialParams, kind: SocialKind) -> Bounds;   // 公积金按档位取下限
pub fn contribution(base_cents: i64, bounds: &Bounds, rate: Decimal)
    -> Result<Decimal, DomainError>;                                   // 截断 → 精确乘；取整在调用方
pub fn critical_illness_person(params: &SocialParams) -> i64;
pub fn unit_contribution(base_cents: i64, bounds: &Bounds, rate: Decimal)
    -> Result<i64, DomainError>;                                       // 单位部分，到分四舍五入（0.2 第 12 条）
```

计算次序（和总纲 2.2"每个公式只在最后一步取整一次"一致）：**截断 → Decimal 乘比例 → 按项目的 `rounding`
取整**（取整函数复用 `payroll::round_item`，`crates/hr-domain/src/payroll.rs:415`；大病是整数分、不乘比例）。

`compute_line` 的接入（`crates/hr-domain/src/payroll_run.rs:447-779`）：

| 步 | 现状 | 改动 |
|---|---|---|
| 第 4 步 手工项（`:502-556`） | 遍历"输进来的"项目，只处理 `source = Manual` | 不改；五个计算项变成 `Formula` 后自然被跳过 |
| 新 第 4.5 步 社保个人部分 | — | `rules.social` 为 `None` 且五个槽里有启用项目 → 每个计发的人一条问题（"还没有设置各险种的缴费比例和基数上下限，请到缴费参数里填入"）；否则逐槽算：`other_unit` / `none` 不出数，`own` 缺基数 → 问题（0.2 第 11 条），有基数 → 1.3 的公式 + 项目取整 |
| 第 6 步 Q（`:558-568`） | 只加"输进来的"扣款项 | 改为：输入项（L/N 和使用者自定义的）+ 五个社保槽的金额 |
| 第 7.7 步 覆盖（`:632-641`） | 只认个税那一格的 `overrides` | 泛化成"对个税槽和五个社保槽都查 `overrides`"（R 的机制照旧） |
| 第 9 步 工会经费基数 | 遍历输入项 | 不改——五个槽不在 `is_input_item`（`payroll_run.rs:404-425`）里，自然不进 |
| 第 10 步 实发 | 调整记录通道（`:683-703`） | 不改——补扣欠款走这里 |
| `tax_amounts`（`:781-845`） | 专项 / 其他扣除只数"输进来的"扣款项（`:786-789` 的过滤） | 改为"带对应计税属性的扣款项全部计入，不筛来源"——K/M/O/大病/公积金变成公式项后靠这一条进累计专项扣除；L/N 属性是"与计税无关"，不受影响 |

**单元测试要覆盖的边界**（领域分册第 4 章的格式，每个函数都有）：

1. 基数低于下限按下限、高于上限按上限、正好等于上下限；公积金按单位档位的下限。
2. 比例切换的月份：生效月当月用新比例、上月用旧比例（`pay_rule::effective` 的边界，`pay_rule.rs:656-661`）。
3. 固定加项：大病 1 元照加；单位 37.7 只进缴费明细不进工资。
4. 取整：公积金到元四舍五入（预置属性 `seed.rs:762-763`）、社保到分；三种 `RoundMethod` 各一条。
5. 比例的小数精度：0.007（失业个人 0.3%）乘 4,403.00 元这类三位小数的精确性（Decimal，无浮点）。
6. 月中入职 / 离职：不折算（0.2 第 10 条），参保起始月 = 缴费月份当月照整月扣。
7. 参保状态：`own` 算、`other_unit` 该槽不出数、`none` 不出数；`own` 没有基数 → 问题、算不出来。
8. 整月级：社保键一个版本都没有 → `PayRuleSet.social` 是 `None`，五个槽有启用项目时每个计发的人进
   "算不出来"（整月不报错，缺参数可以之后补、补完重算）；有版本但值坏 → 整月报错（`field` 是键）。
9. 换挡的生效日期（二期方案 5.8 点名的测试）：1 月发放的 12 月工资表（缴费月份 = 12 月）用 12 月的基数和比例，
   2 月发放的 1 月工资表用 1 月的；医保基数 9 月换挡、公积金 1 月换挡 + 9 月上限换挡各一条
   （数据用昆明参考第 2、4 节的数）。
10. **旧快照复算不变的回归**：`snapshot.rs` 的编造样例（`crates/hr-domain/src/snapshot/` 下，`include_str!` 引入）
    不加社保输入、不加五个槽，重算结果必须和现在逐项一致（`snapshot.rs:9` 的规矩：公式要变时才升
    `SNAPSHOT_FORMAT`，本步不升级，见第 5 条）。

**算一个人的完整次序（改造后的 `compute_line`，共 12 步；标 ● 的是本步新增或改动）**：

1. 不计发的人金额为空、跳过（`payroll_run.rs:454-457`）；
2. 薪酬标准取现行一段；
3. 不足整月的折算系数与发薪项（年薪制 / 固定月金额两条路，社保不折算）；
4. 手工项按项目取整（考勤扣款、驻村补贴、L / N……）；
5. ● **社保个人部分**（新第 4.5 步）：五个槽逐槽算，缺参数或缺基数的记问题；
6. 应发工资 J（计入应发的发放项 − 扣款项 + 勾"计入应发"的调整）；
7. ● 社保合计 Q = 输入项（L / N 等）＋ 五个槽的金额；
8. ● 个税 R：`tax_amounts` 把五个槽按计税属性计入累计专项扣除；被覆盖的槽采用覆盖值；
9. 扣款合计 S、税后工资 T；
10. 工会经费 U（基数取 J 或 T）；
11. 实发 V = T − U ＋ 调整记录（含自动生成的补扣欠款，不计税、只进实发）；
12. 实发 < 0 照算照存；服务层在此之上做欠款判定与自动记账（1.4.4）。

**快照与复算**：`SNAPSHOT_FORMAT` 保持 1（`crates/hr-domain/src/snapshot.rs:27`）。`EmployeePayInput.social`
带 `#[serde(default)]`、`PayRuleSet.social` 是 `Option`、五个槽可选且完整性检查只认原 10 槽——三件事合起来，
第 1 步的旧快照（K～P 是手工项、输入里没有 `social`、参数里没有社保键）在新程序里重算：
走手工项路径（`payroll_run.rs:502-556`）、Q 照旧、社保参数为 `None` 不触发任何社保逻辑，逐项与存的
`result_json` 一致。新封账月份的快照带全参保、基数、参数版本（社保键进 `rule_versions_json`，
`crates/hr-domain/src/pay_model.rs:903-904`），复算不查库。

### 1.3 参数（登记在 `pay_rule::RULES`，`crates/hr-domain/src/pay_rule.rs:145-274`）

全部 `scope = Contribution`（按缴费月份取值）。参考值按昆明参考第 2～4 节抄录，可信度照原文标注；
"按现行政策填入"只填值，**生效月份由使用者填**（养老 / 失业 / 工伤 2026 年上下限的起算日原文没有写，
昆明参考第 5 节）。参数值不自动写进正式库（总纲 1.5 第 1 条）；演示库由示例数据直接填上。

| 键 | 值类型（`RuleKind`） | 结构化值的写法与参考值 | 可信度（昆明参考） |
|---|---|---|---|
| `social.rate_pension` | Structured | `{"unit":"0.16","person":"0.08"}` | 已核对原文 |
| `social.rate_unemployment` | Structured | `{"unit":"0.007","person":"0.003"}`（2026 年延续文件未查到） | 已核对原文（数值）；延续性未核实 |
| `social.rate_medical` | Structured | `{"unit":"0.099","person":"0.02"}`（含生育，拆分未核实） | 只见于搜索摘要 + 2017 文件摘要 |
| `social.rate_maternity` | Structured | `{"unit":"0","person":"0"}`（已并入医保，说明里注明） | 未核实 |
| `social.rate_injury` | Structured | `{"unit":"","person":"0"}`（行业基准费率 0.2%～1.9%，本单位值由使用者录；单位栏为空时缴费明细的单位部分写"未设置"） | 区间已核对；本单位值未核实 |
| `social.rate_hpf` | Structured | `{"rate":""}`（单位与个人一致，5%～12% 自主申报；`unit` 必须等于 `person` 由解析函数校验） | 区间只见于搜索摘要；本单位值未核实 |
| `social.base_bounds` | Structured | `{"upper":"22017.00","lower":"4403.00"}`（养老、失业、医疗含生育、工伤共用一套） | 已核对原文（云人社发〔2026〕8 号） |
| `social.hpf_bounds` | Structured | `{"upper":"32543.00","lower":"2270.00"}`（上限加本单位的一个下限；2026-12-27 起不分档。v0.1.0 存的四栏写法照旧读得出来，不再往里存） | 已核对原文（2026-09-01 起；下限是一类区的数） |
| `social.critical_illness` | Structured | `{"unit":"37.70","person":"1.00"}` | 只见于搜索摘要（2021 年标准）；现行标准未核实 |
| `social.hpf_district` | （2026-12-27 起不再登记） | v0.1.0 的 `class1 / class2 / class3`；旧库里还有，只为读旧库留着 | — |

说明里写清口径来源（如"2026-09-01 起，云人社发〔2026〕8 号"）和可信度分级；正式使用前由经办人核对录入
（昆明参考第 1 节的原则）。公积金 2026 年年初的旧数（上限 32,470、下限 2,170 / 2,020 / 1,870，已核对原文）
在编辑器的说明里提示"年初版本另存一条 2026-01 起的记录"。`Ratio` 的"0～1、最多 4 位小数"校验
（`parse_ratio`，`pay_rule.rs:484-504`）覆盖全部比例字段；上下限的金额字段走 `money::parse_cents`。

### 1.4 服务层用例（`hr-app`）

新文件 `crates/hr-app/src/pay/social.rs`（参保、基数、欠款的用例和欠款的自动记账）。缴费参数**不写新用例**：
复用 `rules.rs` 现有的 `pay_rules()` / `save_pay_rule` / `void_pay_rule`（`crates/hr-app/src/pay/rules.rs:493-533`，
保存走 `validate_rule`，社保键的校验由 1.2 的解析函数承担），界面照工资规则页的版式另起一页。
写用例的统一写法照存储与服务分册 3.1：事务外壳 + `_in` 主体 + 针对月份的写先调 `ensure_editable`
（`crates/hr-app/src/pay/mod.rs:74`）+ 日志。

**1.4.1 主数据用例**（`impl HrService`，签名照现有的用例风格——编号类型从 `hr_domain::pay_model` 取，
行结构放 `pay/view.rs`；`_in` 主体不列，照存储与服务分册 3.1 的两层写法）：

```rust
pub fn enrollments(&self, filter: SocialFilter) -> Result<Vec<SocialEnrollmentRow>, AppError>;
pub fn save_enrollment(&self, row: &mut SocialEnrollment) -> Result<(), AppError>;
pub fn void_enrollment(&self, id: SocialEnrollmentId, reason: &str) -> Result<(), AppError>;
pub fn social_bases(&self, filter: SocialFilter) -> Result<Vec<SocialBaseRow>, AppError>;
pub fn save_social_base(&self, row: &mut SocialBase) -> Result<(), AppError>;
pub fn void_social_base(&self, id: SocialBaseId, reason: &str) -> Result<(), AppError>;
pub fn preview_base_batch(&self, plan: &BaseBatchPlan) -> Result<BaseBatchPreview, AppError>;
pub fn batch_adjust_bases(&self, plan: &BaseBatchPlan) -> Result<BaseBatchReport, AppError>;
pub fn prev_year_avg_gross(&self, employee: EmployeeId, year: i16) -> Result<PrevYearAvg, AppError>;
pub fn arrears_list(&self) -> Result<Vec<ArrearsRow>, AppError>;
pub fn arrears_balance(&self, employee: EmployeeId) -> Result<i64, AppError>;
pub fn record_manual_recover(&self, employee: EmployeeId, period: PayMonth,
    amount_cents: i64, reason: &str) -> Result<(), AppError>;
pub fn void_arrears(&self, id: SocialArrearsId, reason: &str) -> Result<(), AppError>;
pub fn override_social(&self, month: PayMonth, employee: EmployeeId,
    item_code: &str, cents: Option<i64>, reason: &str) -> Result<usize, AppError>;
pub fn export_social_detail(&self, month: PayMonth, path: impl AsRef<Path>,
    reveal_sensitive: bool) -> Result<SocialDetailExport, AppError>;
```

`SocialFilter`（部门、险种、状态、是否含作废）、`BaseBatchPlan`（范围、险种多选、新基数、起始月、说明）、
`ArrearsRow`（人、余额、构成、最早未还月份）等视图结构的字段清单放 `pay/view.rs`，施工时照
`SalaryStandardRow` / `AgentTaxRow` 的样式补文档注释（`view.rs:425`、`:548`）。

各用例的行为契约：

| 用例 | 参数 → 返回 | 错误情况 | 日志（操作类型 / 对象 / 摘要句式，一律不写金额） |
|---|---|---|---|
| `enrollments` | 筛选（部门、险种、状态、是否含作废）→ `Vec<SocialEnrollmentRow>`（工号姓名部门已翻译，总纲 1.5 第 10 条） | — | 只读 |
| `save_enrollment` | `&mut SocialEnrollment` | 段重叠（同人同险种）、月份倒置、员工不存在 | `register` / `modify` + `social_enrollment` + "某（工号）的××参保登记为 / 改为…" |
| `void_enrollment` | id、原因 | 已作废 | `void` + `social_enrollment` |
| `social_bases` | 同上 → `Vec<SocialBaseRow>`（带参考值列） | — | 只读 |
| `save_social_base` | `&mut SocialBase` | 同上；金额为负 | `register` / `modify` + `social_base` |
| `void_social_base` | id、原因 | 已作废 | `void` + `social_base` |
| `preview_base_batch` / `batch_adjust_bases` | 范围（部门或人员清单）、险种（可多选）、新基数、起始月、说明 → 预览每人的旧段怎么截止、新段怎么起；确认后写入 | 范围里有人不在册；金额非法；写入前重校验（预览和写入之间数据变了就拒） | `register` + `social_base` + "批量调整 N 人 M 险种的缴费基数，自 YYYY-MM 起" |
| `prev_year_avg_gross` | 员工、年份 → 合计、月数、月平均（0.3 假设 4） | 上年没有已封账月份 → 全零 + 说明文字 | 只读 |
| `arrears_list` / `arrears_balance` | 员工或全员 → 欠款行（含构成：哪笔产生、哪笔补扣）、余额 | — | 只读 |
| `record_manual_recover` | 员工、金额、挂哪个编辑中月份、原因 → 手工收回一笔（本人交现金、离职结算等**不从工资扣**的场景）：落一笔**负数**的台账记录，不写补差、不重算工资；要从工资里扣的照旧在"一次性发放与补差"里登记补扣欠款 | 金额超过余额；月份不是编辑中 | `register` + `social_arrears` + "某（工号）收回社保欠款一笔" |
| `void_arrears` | id、原因（`source = auto` 的行只能整月随重算重写，不能单独作废） | 已作废；行所属月份已封账（触发器也拦） | `void` + `social_arrears` |

**启用自动计算（`social_auto_status` / `enable_social_auto`；2026-12-26 主会话审阅时加的，理由见 0.5 第 1 条）**：

- `social_auto_status()` → 有没有启用（五个预置项目是不是已经带公式）、哪天由谁启用的（从操作日志里取那一条）。
- `enable_social_auto()`：一个事务里做完四件事——① 核对五个预置项目都在、都还是手工项、内置标记没被改过，
  不满足就拒（说明是哪一项不对）；② 把它们的 `source` 改成 `formula`、`formula` 改成对应的槽（1.2 的对照表）；
  ③ **编辑中的月份里这五项已经手工填过的数原样转成"覆盖值"**（`origin = Override`、原因写"启用自动计算之前手工填的数"），
  不让使用者录过的数无声消失，已封账月份不动（快照照旧复算）；④ 对编辑中的月份逐个重算（和③同一个事务）。
  返回：转成覆盖的格数、重算了几个月、其中几个人因此进了"算不出来"。
- 日志：`modify` + `pay_item`，摘要"启用社保公积金自动计算：五个项目改为按基数和比例计算；编辑中月份 N 格手工数转为覆盖值"（不写金额）。
- **只做单向**：不提供"停用"。真要退回手工录入，属于数据修复，不在界面上给入口（二期方案没有这种场景；
  使用者提出来时另议）。启用之前界面要二次确认，说明三件事：K / M / O / 大病 / P 变成计算列、手工填数改走"改为手工数"、
  没录参保和基数的人会算不出来。
- 示例库（S10）在生成演示月份之前先启用；演示版的补缺只在它要建演示月份时启用，并在输出里写明。

**1.4.2 接入计算**（改 `input.rs` 的 `assemble`（`crates/hr-app/src/pay/input.rs:69-135`）和
`entries.rs` 的 `recalculate_in`）：装配时按**缴费月份（= 工资月份）**给每人取各险种的参保状态和基数
（同一段日期段取值的写法照薪酬标准的 `effective_segment`，`input.rs:139`），装进 `EmployeePayInput.social`；
状态是 `own` 而缺基数不在这里拦——交给领域层记问题（1.2 第 7 条），问题进 `PeriodOutput::problems`、
页面"算不出来"清单和 `close_check` 的拦阻项，机制现成（`crates/hr-app/src/pay/closing.rs:183-186`）。

**1.4.3 手工覆盖**（照"按扣缴端的数改 R"的现成机制；`crates/hr-app/src/pay/tax_check.rs:708-860` 的
`apply_agent_tax_in` 就是模板——校验、写格、重算、日志的顺序照它）：
新用例 `override_social(month, employee, item_code, cents, reason)`——

- 只接受五个社保槽的项目（项目 `source` 是 `formula`）、月份可编辑、原因必填；
- 把那一格写成 `origin = Override`、生效数是覆盖值，系统数由随后的重算刷进 `system_cents`
  （两列的约定见 `004_payroll.sql:162-167`）；
- 恢复系统数直接复用 `clear_override`（它按编码找格，本来就是通用的，
  `crates/hr-app/src/pay/entries.rs:970-1026`）；
- 工资表格子上的"改过"记号沿用 `PayLineView.overrides` 的现有显示（`crates/hr-app/src/pay/view.rs:204-206`）；
- 公式格仍然不可直接键入（`set_entries` 只收手工项，`crates/hr-app/src/pay/entries.rs:10`）——粘贴、按模板导入
  遇到 K～P 列时，按**项目当时的来源**判断：启用之后这五个项目是公式项，自动落出可键入 / 可粘贴的范围，
  预览把它们列为"计算列，请逐格用覆盖录入"；**没启用的库里它们还是手工项，照旧可键入、可导入**。
  `MANUAL_ITEM_CODES`（`crates/hr-app/src/pay/sheet_import.rs:66-77`）是给没启用的库用的，不要把五个编码写死地移走；
- 日志 `modify` / `pay_entry`，对象 `YYYY-MM:<工号>`，摘要带原因不带金额。

**1.4.4 欠款与垫付**（答复⑤的落地；和第 1 步"实发为负"机制的关系）：

- **欠款产生**：`calculate_in` 算完之后，对每个"计发且实发 < 0、且扣掉社保个人部分之前实发 ≥ 0"
  （0.3 假设 3）的行，写一笔 `social_arrears`（`source = auto`，金额 = −实发）；对"在名单但不计发
  （`pay_member.included`，`crates/hr-domain/src/pay_model.rs:920-921`）且当月仍参保"的人，
  写金额 = 本月应扣合计。
  同一个事务里重写本月的 `auto` 行（重复计算幂等）：逐人对账——没有就加、有就改、不再需要的作废
  （原因写"重算后不再产生"），**不物理删除**（红线 2；2026-12-26 主会话审阅时改掉"先清掉再重写"的说法）。
  已封账月份的 `auto` 行冻结（触发器拦住），欠款随之定稿。
  "扣掉社保个人部分之前实发"的定义（判定只写这一处，服务层和测试都用它）：
  `净额(前) = 应发 J − 个人所得税 R − 工会经费 U − 不在社保合计里的其他扣款 − 除补扣欠款外的调整记录`；
  它只用 `calculate` 已经算出的格，不需要重算——把五个社保槽的金额从 Q 里扣掉再按第 8～10 步的式子拼回来即可，
  精确到分（各格都是取整后的整数分）。社保个人部分应扣合计 = 五个槽的金额之和（覆盖的按覆盖值）。
- **补扣**：`calculate_in` 装配之前，对"欠款余额 > 0 且本月计发"的人生成一笔补差记录：
  `pay_adjustment`，`kind = back_deduct`、`tax_method = none`、`category = arrears`
  （名目"补扣欠扣"已存在，`crates/hr-domain/src/pay_model.rs:708-709`）、`in_gross = in_union_base = false`、
  `auto = 1`、金额 = **min(余额, 本月补扣前实发)**（负数，0.3 假设 2），`reason` 写"补扣社保欠款（自 YYYY-MM 起）"；
  补扣前实发用第一遍计算的结果（第一遍不算本月份 `auto` 的补扣记录），生成后再算第二遍
  （两遍都在同一个事务里）；上限小于 0 时本月不补扣。补扣可用的余额**不算本月份 `auto` 的两类记录**——
  本月刚产生的欠款不能在本月就补扣（`arrears_balance_in` 的 `exclude_period` 参数）。
  本月的 auto 补差同样在同一个事务里重写：没有就加、有就改、不再需要的作废（原因写"重算后不需要补扣"），不物理删除，幂等。同样"先清本月的 auto 补差再重写"，
  幂等。`origin_period_id`：**扩展校验**——`category = arrears` 的补扣允许为空（欠款是多个月累积的，
  不对应单一原月份；现校验"补发、补扣必填"，位置在 `crates/hr-app/src/pay/adjustments.rs` 的保存校验，
  施工时改；领域层的 `check_adjustment`（`payroll_run.rs:718-765`）不涉及这一条，不用动）。
- **为什么"补扣"复用 `pay_adjustment` 而"产生"用新表**：补扣是现金动作，要进实发（第 10 步的调整记录通道，
  `payroll_run.rs:683-703`）、进工资表页面的"本月补差净额"（`crates/hr-app/src/pay/view.rs:226`）、
  进快照（`EmployeePayInput.adjustments`）、进封账后的作废流程（`void_adjustment`）——这些都现成；
  产生只是台账记录，不进任何计算，塞进 `pay_adjustment` 反而要给"没有现金动作的负数记录"造一种新语义。
- **余额** = Σ `social_arrears`（未作废）− Σ `pay_adjustment`（`category = arrears`、未作废、`kind = back_deduct`）。
  一处定义，服务层一个函数，明细导出和界面都调它。
- **封账检查的延伸**：`close_check_in` 第 ⑥ 条（实发为负又没填说明的行拦住，
  `crates/hr-app/src/pay/closing.rs:230-241`）对"已自动记欠款"的行不再拦，确认框里照列并注明
  "已记欠款，单位垫付中"；其他负实发行照旧拦。`NEGATIVE_NET_HINT` 的文字补一句欠款的出路
  （`payroll_run.rs:52-53`）。
- **日志**：自动记账不逐人记日志（人数写进 `calculate` 的既有日志摘要："……N 人社保个人部分工资不够扣已记欠款、
  M 人补扣欠款"）；手工登记、作废逐笔记（见 1.4.1 的表）。

**1.4.5 快照与复算**：`replay_period`（`crates/hr-app/src/pay/closing.rs:640`）机械不变；新封账月份的快照带
`social` 输入和社保参数版本，复算走同一 `calculate`。补扣是 `pay_adjustment`，已进快照；`auto` 补差在封账时
已经定稿，复算按存的数来。欠款台账不进快照（它可以从"实发为负 + 参保基数"推回，且不参与计算）。

**1.4.6 缴费明细表导出**（新用例 `export_social_detail(month, path, reveal_sensitive)`，放 `export.rs`，
照 `export_payroll` 的骨架：`crates/hr-app/src/pay/export.rs:454-537`）：

- 一张工作簿一张工作表"社保缴费明细"，长表每人每险种一行：工资月份、工号、姓名、部门、身份证号
  （默认掩码，勾选后完整值并二次确认——照工资表导出的同一套）、险种名称、参保状态、缴费基数（截断前的
  登记值）、截断后基数、单位比例、单位部分、个人比例、个人部分、大病固定加项、本月垫付（当月新产生的欠款）、
  累计未还余额、备注。`other_unit` 的行单位部分写"其他单位缴"；`none` 的险种不出行；大病只有医疗那一行带；
  表尾合计。列的取舍等使用者看样后再调（0.2 第 14 条）。
- 数据来源：参保 + 基数 + 参数 + 装配（和页面同一套；导出不触发计算，编辑中、已封账都能导，已作废报错——
  同 `ensure_exportable` 的口径，`crates/hr-app/src/pay/export.rs:412`）。
- 文件名：`{公司简称}社保缴费明细{YYYYMM}`（`export_file_names` 加一栏，`export.rs:542-559`）。
- 日志：`export` + `pay_period`，摘要"导出 YYYY-MM 社保缴费明细：N 人、M 行"，不写金额不写路径
  （交付分册 1.7 的规矩，`docs/phase2-dev/delivery.md` 1.7）。

### 1.5 界面需要的东西（服务层给界面的视图，尽量复用 `pay/view.rs` 的做法）

| 页面 / 对话框 | 服务层给什么 | 复用什么 |
|---|---|---|
| 参保信息页 | `enrollments()` 的行（已翻译）；保存 / 作废的错误走 `AppError::Issues` 就地提示（总纲 2.3） | 列表页骨架照薪酬标准页（`crates/hr-ui/src/pages/pay/standards.rs` 的列表 + 对话框做法） |
| 欠款余额块（参保信息页顶部） | `arrears_list()`：姓名工号、余额、最早未还月份，行可点开看构成 | 空状态照组件库现成组件（一期约定） |
| 缴费基数页 | `social_bases()` 的行（含"上年度月平均应发"参考值列）；批量调整的预览结构——行 + 每行问题的"先看后写"做法 | 预览照 `EntryEditPreview`（`view.rs:153`）；向导步骤条照导入向导 |
| 缴费参数页 | 复用 `pay_rules()` / `PayRuleView`（`view.rs:472`）；两个结构化键的编辑器需要领域层的 `parse_*` / `format_*` 往返，页面不自己拼 JSON | 行式版式、版本历史、"按现行政策填入"照工资规则页（`crates/hr-ui/src/pages/pay/rules.rs`）；结构化编辑器照预扣率表的对话框 |
| 工资表页 | `PayrollView` 不加新结构：五个槽的金额在 `amounts`、覆盖在 `overrides`（`view.rs:180-208`）；`WarningKind` 加 `ArrearsCharged` / `ArrearsRecovered` 两个提醒种类（`view.rs:240-246`），文字说清发生了什么，金额界面从 `amounts` 取 | 提醒横幅、封账确认框的行都是现成容器 |
| 补差对话框 | 不变；`category = arrears` 的补扣在清单里照显示，`auto` 的行标注"系统生成" | `AdjustmentRow`（`view.rs:495`）加一个"是否系统生成"的展示字段即可 |
| 员工详情"薪酬"页签 | 本步不做（二期方案排在第 3 步）；本步先把欠款余额放进参保信息页，第 3 步做页签时直接调 `arrears_balance` | — |

## 二、工作包

依赖方向：领域 → 存储 → 服务 → 界面（`AGENTS.md` 第 2 节），不能并行；界面层里文件互不重叠的包可并行。
量级是对照第 1 步工作包的相对估计（小 / 中 / 大），不是工期承诺。

| 包 | 名称 | 做完的样子 | 文件范围（新增 ⊕ / 修改 ✎） | 依赖 | 验收命令与要点 | 量级 |
|---|---|---|---|---|---|---|
| S1 | 领域：险种、参数、个人部分计算 | `SocialKind`、`EnrollStatus`、五个公式槽、`SocialParams`、`contribution` 等纯函数、`PayRuleSet.social`、`compute_line` 第 4.5 步、Q 与 `tax_amounts` 的扩展、快照兼容三件套，全部带单元测试 | ⊕ `crates/hr-domain/src/social.rs`；✎ `pay_model.rs`（枚举、槽、`REQUIRED`、三张新表的结构体和编号类型）、`pay_rule.rs`（`RuleScope::Contribution`、新键、解析）、`payroll_run.rs`（输入字段、第 4.5 / 6 / 7.7 步、`tax_amounts`、完整性检查改 `REQUIRED`）、`lib.rs`（登记模块）；`snapshot/` 样例**不改**（回归盯住） | — | `cargo test -p hr-domain`；要点：1.2 列的 10 组边界逐条有测试；旧快照样例重算逐项一致；`PayFormula::ALL` 15 项的存库往返测试更新 | 大 |
| S2 | 存储：迁移 005 与仓储 | 三张表、触发器、`pay_adjustment.auto`、`repo::social` 读写函数；升级前的自动备份照旧；**预置项目和种子都不动**（切换由 S3 的 `enable_social_auto` 做） | ⊕ `crates/hr-storage/migrations/005_social.sql`、`src/repo/social.rs`；✎ `src/migrate.rs`（登记 005）、`src/repo/mod.rs`、`src/lib.rs`、`tests/storage.rs`；✎ `crates/hr-domain/src/model.rs`（entity / audit 新编码：`SOCIAL_ENROLLMENT`、`SOCIAL_BASE`、`SOCIAL_ARREARS`） | S1（同批合入） | `cargo test -p hr-storage`；要点：从 004 升上来的库业务数据不动（六个社保项目仍是手工项、已封账月份照旧）；老库升级测试的版本断言 `[3,4]` → `[3,4,5]` 改掉；触发器：已封账月份写 `social_arrears` 被拒；`social_enrollment` / `social_base` 无触发器、日期段可追溯到已封账月份；仓储的增改、作废、按缴费月份取现行一段各有测试 | 中 |
| S3 | 服务：参保、基数、参数、启用 | 1.4.1 的全部用例可用（含 `enable_social_auto`），带集成测试 | ⊕ `crates/hr-app/src/pay/social.rs`、`crates/hr-app/tests/pay_social.rs`；✎ `pay/view.rs`（行结构）、`pay/mod.rs`（登记模块） | S1、S2 | `cargo test -p hr-app --test pay_social`；要点：段重叠被拦、作废不删行、批量调整的预览与写入一致、参考值的合计与月数、参数保存走 `validate_rule`（坏值拒收）、日志无金额；启用：重复启用被拒、编辑中月份里这五项的手工数转成覆盖值且显示的数不变、已封账月份不动、启用后 `set_entries` 拒收这五项、**没启用的库照旧能往 K～P 录手工数** | 中 |
| S4 | 服务：接入计算、手工覆盖、欠款与垫付、快照扩展 | 编辑中的月份算得出六项代扣；覆盖可留痕可恢复；欠款自动记、下月自动补扣、幂等；`close_check` 第 ⑥ 条延伸；旧快照复算回归通过 | ✎ `pay/input.rs`（装配 `social`）、`pay/entries.rs`（`recalculate_in`、`override_social` 挂进 `HrService`）、`pay/closing.rs`（`close_check_in` 第 ⑥ 条、复算）、`pay/adjustments.rs`（`arrears` 补扣允许 `origin` 为空、auto 行的重写）、`pay/mod.rs`；⊕ `tests/pay_social_payroll.rs`、`tests/pay_arrears.rs` | S3 | `cargo test -p hr-app --test pay_social_payroll --test pay_arrears --test pay_closing`；要点：低于 / 高于上下限、比例换挡月、大病另加、取整；`own` 缺基数进 problems；覆盖后系统数保留、恢复后回到系统数；欠款产生 → 补扣 → 还清全程余额正确；重复计算幂等；补扣以实发不为负为限；不计发的人全额记欠款；第 1 步式的月份（无参保无参数）算出来 K～P 为空且不报错；社保参数改动后月份亮"结果不是最新的"、封账被拦 | 大 |
| S5 | 服务：缴费明细表导出 | 长表 Excel 可导出，文件名、日志齐 | ✎ `pay/export.rs`、`pay/view.rs`；⊕ `crates/hr-app/tests/pay_social_export.rs` | S4 | `cargo test -p hr-app --test pay_social_export`；要点：读回逐列核对（照交付分册 1.8 的读回法）；掩码与完整值；合计行；已作废月份报错；日志无金额无路径 | 小 |
| S6 | 界面：参保信息页（含欠款余额块） | "社保"组下新页面可用；1366×768 无横向滚动 | ⊕ `crates/hr-ui/src/pages/social_enrollment.rs` + `…/view.rs`；✎ `nav.rs`（`Page` 枚举、`group()`、`home()`、`id()`、图标、`NAV_GROUPS` 的"社保"组填页并摘掉"第 2 期"标签，`crates/hr-ui/src/nav.rs:27-31`、`:203-208`）、`pages/mod.rs`、`support.rs`（`Go` 变体）、`shell.rs`（只改 `go`）、`tests/a11y_ids.rs`、`tests/table_heights.rs`、`tests/table_widths.rs` | S3（可与 S7、S8 并行） | `cargo test -p hr-ui --test a11y_ids --test table_heights --test table_widths`（页面登记进三个清单）；要点：新增 / 编辑 / 作废对话框、作废要原因、欠款块可点开、空状态引导、表格有真正的高度 | 中 |
| S7 | 界面：缴费基数页（含批量调整） | 列表 + 参考值列 + 批量调整向导（选范围 → 填数 → 预览 → 写入） | ⊕ `pages/social_base.rs` + `…/view.rs`；✎ 同 S6 的登记文件 | S3（可与 S6、S8 并行） | 同 S6 的命令，另 `--test pay_base_ui`（新）；要点：批量预览逐人列出旧段截止 / 新段起始、写入后列表刷新、参考值列显示、向导中途取消不写库 | 中 |
| S8 | 界面：缴费参数页 | "社保"组下新页面：两个结构化编辑器（费率、上下限）+ 三个简单键（大病、档位）+ 版本历史 + "按现行政策填入" + **"自动计算"卡片**（没启用时是"启用…"按钮加二次确认——确认框写明 0.5 的三件事；启用后显示哪天由谁启用） | ⊕ `pages/social_params.rs` + `…/view.rs`；✎ 同 S6 的登记文件 | S3（可与 S6、S7 并行） | 同 S6 的命令，另 `--test pay_social_params_ui`（新）；要点：结构化编辑器往返一致（改一格存回来不串行）、坏值就地提示（带编号的问题行，`AGENTS.md` 第 10 节）、"填入"后仍要核对才能保存、生效月份必填、版本历史作废回到上一版、启用的确认与启用后的状态 | 中 |
| S9 | 界面：工资表页的六项代扣 | K / M / O / 大病 / P 变只读计算格、覆盖入口（带原因）、"改过"记号、欠款 / 补扣提醒；缴费明细导出入口放在工资表页头的导出旁 | ✎ `pages/pay/payroll.rs`、`payroll/view.rs`、`payroll/editing.rs`（五个编码移出可编辑列、覆盖按钮）、`payroll/close_dialogs.rs`（确认框的欠款注明）；⊕ 覆盖对话框（放 `payroll/` 下） | S4、S5（须在 S4 之后；与 S6～S8 无文件重叠但都动登记文件，合入顺序排开） | `cargo test -p hr-ui --test pay_payroll --test pay_editing --test pay_closing_ui --test table_heights`；要点：计算格不可键入（点进去打字无效，照只读格的测法）、覆盖后记号出现 / 恢复后消失、欠款提醒文字、确认框列出已记欠款的行；`a11y_ids` 的激活场景照旧全过 | 中 |
| S10 | 示例与测试数据（统一生成） | 示例库补齐社保情形（第 3 节），演示版 `--top-up` 可补 | ✎ `crates/hr-app/src/sample/pay.rs`（社保输入改为走参保 / 基数 / 参数的写入路径）、`sample.rs`（`TopUp` 加社保字段）；✎ `crates/hr-app/tests/pay_sample.rs` 的断言 | S1～S9 全部 | `cargo test -p hr-app --test pay_sample`；要点：第 3 节列的每一种情形在示例库里各有一人；两次 `--top-up` 幂等；使用者自己登记过的参保基数不动 | 中 |

**并行与合入顺序**：S1 → S2（同批） → S3 → S4 →（S5、S6、S7、S8 可并行，文件互不重叠；S9 在 S4、S5 之后，
和 S6～S8 都要动 `nav.rs` 等登记文件，合入时按包顺序 rebase）→ S10 收尾。四个界面包共享的只有
登记文件（`nav.rs`、`pages/mod.rs`、`support.rs`、三个测试清单），先合的包把登记做完，后面的包只加自己的行。
**2026-12-26 更新**：三个页面的登记（`nav.rs` 的枚举、名称、编号、图标、`NAV_GROUPS` 的"社保"组、
`home()`；`pages/mod.rs` 的模块、字段、构造、`connect_shell`、`view`；`tests/a11y_ids.rs` 和 `tests/shell.rs`
的清单）已由主会话在主目录一次做完，三页此刻是空壳（`pages/social_enrollment.rs`、`social_base.rs`、
`social_params.rs`，构造函数 `(service, hub, window, cx)`）。S6～S8 只把各自的空壳换成真页面，
并在 `tests/table_heights.rs`（`rows_of` 的分支和清单）、`tests/table_widths.rs`（清单）里各加自己的一行；
不再动 `nav.rs` 和 `pages/mod.rs`（确有跨页跳转时才在 `support.rs` 加 `Go` 变体、`shell.rs` 的 `go` 加分支，
动之前先留原文件副本，合并时三方比对）。

**受影响的现有测试**（施工前逐个打开核对，这里是读代码判断的清单）：

- `crates/hr-storage/tests/storage.rs`：迁移版本断言与"全部表"清单（总纲 2.5 已点过名，`docs/phase2-dev-plan.md:190`）。
- `crates/hr-app/tests/pay_rules.rs`：`RULES` 的总数、`resolved_versions` 的版本数（现在 13 项，`pay_rule.rs:815-816` 的注释）
  ——社保键**存了版本之后**才会多，没存的库不变；缺参数报错的指路文字。
- **S1～S9 的验收底线（2026-12-26 主会话审阅时定）**：预置项目不由迁移切换之后，现有全部测试用的库都是"没启用"的库，
  K～P 仍是手工项——`cargo test --workspace` 的结果应当和第 1 步做完时逐个一致。凡是现有测试需要改才能过，
  先在汇报里说明为什么，不许直接改断言；`pay_entries`、`payroll_flow`、`pay_export`、`pay_slips`、界面各测试里
  往 K～P 录手工数的铺垫都应当原样通过。
- 真正要成批改测试的是 S10（示例库启用之后），清单见第三节。
- `crates/hr-ui/tests/a11y_ids.rs`、`table_heights.rs`（`rows_of` 加三个新页面的分支，`table_heights.rs:33-60`）、
  `table_widths.rs`（三页进"该一屏看得全"的清单，`table_widths.rs:75-98`——缴费参数页的结构化编辑器是弹层，
  不占表格宽度）。
- `crates/hr-domain/src/pay_model.rs` 的枚举往返测试（`PayFormula` 10 → 15 项）与
  `crates/hr-domain/src/payroll_run.rs` 里手工项、合计的既有用例。

## 三、测试数据（模块做完后统一生成，使用者要求"先完成社保模块，再统一生成测试数据"）

走一期定下的"补缺"方式（`cargo run -p hr-app --example sample_db -- <数据目录> --top-up`，`HrService::top_up`；
程序要关着，演示库是使用者的测试痕迹、不能重建；补缺前 `top_up` 会自动备份（`before-import-` 开头，
`AGENTS.md` 第 10 节），执行人是使用者）。写法照 `crates/hr-app/src/sample/pay.rs` 的路径：
在自己的事务里直接调各用例的 `_in` 主体，时间取传入的 `at`（`sample/pay.rs:4-10`）；幂等：该有的都在就什么都不补，
使用者自己登记的不动。

**先启用再建月份**（2026-12-26 主会话审阅时补）：示例库生成演示月份之前先走 `enable_social_auto_in`——新建库这样，
给演示版补缺、要建演示月份时也这样；补缺时库里已有更晚的工资月份、不建演示月份的话就不启用，并在输出里写明。
**这一步会让一批现有测试受影响**（第 1 步 WP39 的教训重演）：示例库一旦启用，示例月份里的 K～P 就是按基数比例算出来的，
凡是拿示例库往 K～P 录手工数、或者断言"六项代扣档"那套手工数的测试都会变。S10 开工第一件事是 grep
`social_pension`、`social_unemployment`、`social_medical`、`social_critical_illness`、`social_hpf` 在 `tests/` 里出现的地方，
列出清单再逐个改；改完在主目录重跑全仓库，别只信副本里通过。

示例库要补的社保情形（各险种比例、上下限全部用昆明参考的数；参数装一套 2026 年版本 +
一条 `2026-09` 起的医保换挡基数版本，制造"跨 9 月的月份基数不同"）：

1. 全体示例员工：参保信息（本单位缴）+ 各险种基数——基数按各档年薪酬推一个整数；R11 年薪 480,000 →
   月约 40,000 > 上限 22,017，天然一个"高于上限"的例子（`sample/pay.rs:64-66`）。
2. 至少一人基数低于下限（例：4,000 < 4,403，按下限 4,403 算）。
3. 卜四八（E2020028，`sample/pay.rs:143`）：养老、失业"其他单位缴"——K / M 不出数，L / N 照旧手工给数。
4. 一人一个险种"不缴"（例：公积金不缴，P 无数）。
5. 陶二十六、姜二十七（内退，`sample/pay.rs:176-182`）：生活费不够扣——按现档基数算出每月欠款，逐月记欠款；
   到示例"编辑中"那个月能看到自动补扣和未还余额。
6. 魏二十五（借调不计发，`sample/pay.rs:212-213`）：参保照缴，每月全额记欠款，余额逐月增长，无一笔补扣。
7. 一个基数年度换挡的验证点：已封账月份跨医保 9 月换挡，前后两月截断基数不同。
8. 一个覆盖的例子：某人的公积金某月"改为手工数"（编造一个补缴分摊的原因），格上有记号、日志有原因。
9. 参数：昆明的费率、上下限、大病随示例填入（公积金下限取一类区的数；2026-12-27 起不分档）（取值来源同"按现行政策填入"的
   `pay_rule::default_value`，`pay_rule.rs:287-291`）。

**完成记录（2026-12-26，S10 已合并进主目录）**：九类情形里第 1～6、8、9 条各有一人，谁是什么情形、在哪个页面看什么
见 `sample-data.md` 第 2 节。**第 7 条当晚补上了**（使用者答复"补一个 2026-08 的"）：示例库多一个 2026-08 的已封账月份，期初累计数前移到
截至 2026-08；只进新生成的示例库，已生成的库补不出来；9、10 月缺着（示例只带三个月），接不接受等使用者定
（全文在 `sample-data.md` 第 4 节）。生成顺序是"参数 → 参保、基数 → 先启用 → 标准、扣除、期初 → 建月份"；补缺时
两个演示月份都在的库什么都不做，要建演示月份的才启用，库里已有更晚月份的不启用并在输出里写明去路。受影响的现有测试
11 个测试程序（服务层 3 个、界面 8 个）和界面测试的公共夹具，清单和改法见验收记录；都是把"示例库没启用"的前提换成空库夹具
`common::pay_service` 或改用服务层的 `enable_social_auto()`，断言没有放宽。戚二十八"实发为负"的来路改成考勤扣款造成（扣社保前已是负数），
封账演练的剧本不变。全量测试结论、截图索引见 `acceptance.md`。

**完成记录补充（2026-12-26 下午，使用者对验收记录第 10 节前六条的答复已落实）**：① 工资表页的提醒两条以上时收成一行
"提醒 N 条，点开看"，点了"展开"才逐条画（只管这个会话；1366 × 768 下表格从 2 行变成 5 行）；② 参保信息页的欠款余额块
可以整个收起（记进界面设置 `ui.social_enrollment.arrears_folded`，1366 × 768 下表格从 3 行变成 5 行），窗口矮到连卡片的
最小高度都给不出时整页可以滚动（1024 × 640 下表格原先一行都露不出，现在至少两行、能往下滚）；③ "欠款下月补、不够时垫付"
的理解使用者确认是对的；④ 启用后没登记某个险种的人维持"算不出来并提醒"；⑤ 工会经费改成税后工资不大于 0 时为 0
（`hr_domain::payroll::union_fee`，示例库里陶二十六、姜二十七、戚二十八的实发跟着变成 −229.75、−829.75 / 0.00、−1,374.51）；
⑥ 演示版换成了新程序（数据库没动，第一次启动时自动备份并升级结构）。新增界面测试 `pay_notices` 和参保信息页的两条版面用例。

## 四、验收与未验证项

### 4.1 自动检查（每包的命令见第二章；全部完成后再跑一遍门禁）

- `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo test --workspace --no-fail-fast`（带 `--no-fail-fast`：第一个失败不挡住后面的数，`AGENTS.md` 第 10 节）。
- 领域边界：1.2 的 10 组边界全部有断言；旧快照样例重算逐项一致（红线 5：没跑过就写"未验证"——这条跑过了才算数）。
- 服务对账演练（二期方案第 8 章"第 2 步"的验收）：录完参保、基数、比例之后，用上一个月（已按第 1 步手工录过
  K～P 的月份）让系统算六项代扣，和手填值逐人比，差异逐条有书面原因（口径差、覆盖、参考值与实际政策的差）。
- 缴费明细表的人数合计与工资表一致、与参保清单一致。

### 4.2 只能人工做的

- 真实申报时和社保客户端的数逐人比（系统的参考值是昆明的公开数，不是本单位实际执行数——昆明参考第 1 节）。
- 缴费明细表在 Excel 里打开看版式（列宽、千分位、表头），拿给经办人看过样后再定宽表要不要。
- 新版面的真实窗口截图核对（参保、基数、缴费参数三页 + 工资表的新记号 / 提醒；截图进 `docs/screenshots/`，
  记入设计方案 5.x 节；无头测试给不出"一行放不放得下"的结论，`AGENTS.md` 第 9、10 节）。
- 1366×768 下三张新页面的可用性；高分屏缩放（一期起未验证，沿用一期清单）。

### 4.3 风险（按严重程度）

1. **旧快照复算兼容**：完整性检查只认原 10 槽、`resolve` 对社保键缺省放行、`serde(default)` 三处少做任何一处，
   第 1 步已封账月份的复算就断（升 `SNAPSHOT_FORMAT` 是兜底，但等于放弃那些月份的复算）。
   对策：S1 的回归测试先写、盯死；施工时若实在装不下，升版本号的决定要带回给使用者。
2. **手工覆盖与封账 / 重算的相互影响**：现有"缺参数时手工项照存、公式格不写、页面显示'结果不是最新的'"
   的行为（`crates/hr-app/src/pay/entries.rs:14-17`）在五个槽变成公式项后的表现要重新走查：
   参数后补、基数追溯、覆盖后改参数的每个组合，`needs_recalc` 和覆盖值是否都按预期保留。
   对策：S4 的测试矩阵逐组合列用例；`close_check` 的干跑（`closing.rs:160-186`）天然会拦"结果不是最新的"。
3. **欠款的余额一致性**：余额 = Σ−Σ 的推导横跨两张表、三种作废（欠款行、补扣调整、重算重写 auto 行）和封账触发器；
   撤销一笔封账月份相关的记录会被触发器拦、撤销编辑中月份的又会让已生成的下月补扣"多扣"。
   对策：余额只由一个函数计算（1.4.4）；"作废 auto 补扣后须重算该月"写成保存后的固定动作并测试；
   跨年欠款不做清零逻辑，余额一直挂着（0.3 已写明），届时再听使用者口径。

### 4.4 未核实清单（开工前或施工中补）

- 本单位实际执行的公积金比例、公积金属哪一类区、工伤行业费率（只能单位提供，昆明参考第 5 节）。
- 大病医疗统筹费单位部分的现行标准（参考值是 2021 年的）；医保 9.9% 里生育占多少。
- 2026 年度养老、失业、工伤基数上下限的起算日（决定参考值的生效月份默认值）。
- 上年度月平均应发的官方口径（0.3 假设 4）。
- 缴费明细表的样表（0.2 第 14 条）；社保险种要不要进数据字典（1.2 记了差别）。
- `recalculate_in` 内部对公式格的刷新顺序（本方案只约定"覆盖格保留、系统数刷新"的对外行为，
  与 `apply_agent_tax_in` 现状一致，`tax_check.rs:847-853`）；施工时以代码为准。
- 本方案引用的行号对应当天的工作区；后续施工以当时代码为准。
