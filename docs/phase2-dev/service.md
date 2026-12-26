# HR_SYS 二期第 1 步「月度工资表」—— 存储与服务分册

> 日期：2026-12-21；2026-12-22 按交叉评审第 1 轮的 8 条意见修订（3.4 节重写，4.4、4.7、4.8、4.9 节各改一两处）；同日按交叉评审第 2 轮的 3 条意见和总纲 8.6 回改（0.2 按总纲 8.2 回写结论，契约改过的地方全部跟齐：`export_header`、税款差额、`source` 参数、三个行类型、`save_adjustments`、`CloseCheck`、`ReplayReport`、`export_file_names`、写工作簿的两个函数、演示月份从 `at` 推出）；同日按交叉评审第 3 轮的 5 条意见和总纲 8.7 回改（3.4 从快照取数改成调 `payroll_run::tax_amounts`，4.6 加"退还的税款差额不能超过原月份的已预扣税额"，4.8 的 `MonthTotals.status`、`CloseCheck.must_close_first` 和阈值的来源，4.4 期初累计数被拒时按工号报错、个税参数按截至那一期取，4.2 的行带 `joined_by`，`CUSTOM_PREFIX` 的归属，对账工具 ①② 的文件格式，004 里 `pay_adjustment` 的几处注释）　　状态：**设计草案，待评审**。
> 依据：总纲与共享契约 `docs/phase2-dev-plan.md`（下文记作"总纲"，引用它的节号；表、字段、函数签名的**名字以它为准**）；二期工作方案 `docs/phase2-plan.md`（记作"二期方案"）；项目规范 `AGENTS.md`；一期代码（下文引用的 `路径:行号` 都是编写本分册时读过的）。
> 本分册只写存储层（`hr-storage`）和服务层（`hr-app`）的细节：迁移 004、仓储函数、输入装配、每个用例的事务边界、校验顺序、操作日志和交给界面的二次确认信号，以及和一期的衔接、演示数据、测试清单。领域公式在 `domain.md`，页面在 `ui.md`，验收与对账工具的用法在 `delivery.md`。
> 编写本分册时**没有运行 cargo**（任务约束），没有打开 `data/` 和 `target/release/演示版`，没有改动任何已有文件。迁移 004 的 SQL 草案在仓库外用 Python 自带的 SQLite 试跑过（1.2 节写明范围），**没有用项目锁定的 `rusqlite` 所带的 SQLite 跑过**。写"未核实"的地方，施工前要先核实（第九节）。
> 文中出现的金额、比例都是说明用的数，不是任何人的真实工资；示例里的人名一律用"某"，证件号、电话、卡号一律写 `***`。
> "默认口径"指总纲 1.4 表里按二期方案第 10 章的建议答案做的事，答复来了按那一表"答复不同时要改什么"处理；"技术上的默认做法"指为了让各层能同时开工而定下的、和业务无关的做法，评审可以推翻。

## 〇、先看这里

### 0.1 本分册覆盖什么

| 总纲里的工作包 | 本分册写到哪一步 |
|---|---|
| WP2 迁移 004 与存储读写 | 完整的 SQL 草案（十张表、索引、约束、十二个触发器）、`repo/pay.rs` 的函数清单、`Storage` 上的转调、字典合并的改动、要改的一期测试 |
| WP4 预置 | 预置不走迁移的理由、在 `seed.rs` 里补齐工资项目的做法（只写做法，清单以总纲 3.4 为准） |
| WP9 服务层骨架与输入装配 | 用例的统一写法（事务外壳加 `_in` 主体）、`ensure_editable`、`assemble` 的取数步骤、个税累计数（`history`）的装配、任职受雇月份数的数法、自动重算 |
| WP10～WP19 服务层用例 | 逐个写方法签名、校验顺序、步骤、操作日志、交给界面的信号；封账、税额核对、快照复算三个用例写全步骤 |
| WP33 内退生活费改由薪酬标准来 | 对一期代码（`status.rs`、`records.rs`、`rosters.rs`、`import/`）的具体改动点 |
| WP37、WP38、WP40 | 导出两张表和工资条的版式要点、对账工具用到的服务层做法（版式细节留给施工） |
| WP39 演示数据 | 在 `sample` 模块里加工资数据的做法，给演示库"补缺"的步骤（**只写步骤，施工时不执行**） |

不在本分册里的：领域模块的内部算法和单元测试（`domain.md`）、页面和对话框（`ui.md`）、封账演练的测试步骤和验收记录（`delivery.md`）。

### 0.2 契约里发现的问题（总纲 8.2 已逐条裁定，契约已改，本分册已跟齐）

写分册时逐条对照总纲第三章提出的 12 条缺口，总纲修订版在 8.2 逐条给了结论（全部采纳，第 12 条"结构略有不同"），契约改在总纲 1.2、1.5、2.7、3.1、3.3、3.6。下表是每条现在的做法和它落在**本分册**的哪里；以后以总纲为准，这里不再另定做法。

| # | 当初的问题 | 总纲 8.2 的裁定 | 本分册现在怎么做、写在哪 |
|---|---|---|---|
| 1 | 被改成扣缴端数的 R 怎样进入 S、T、U、V 和合计 | 采纳：`EmployeePayInput.overrides: Vec<(String, i64)>`（总纲 3.3），`calculate` 采用它、继续算后面的项 | 3.3 节从 `origin = override` 的格装配 `overrides`；3.5 节第 3、4 步，4.2 节 `clear_override`，4.7 节 `apply_agent_tax` |
| 2 | `set_entries` 不知道改动来自单格、粘贴还是导入 | 采纳：加参数 `source: EntrySource`，`EntryEditReport.source` 是枚举（总纲 3.6、3.7） | 4.2 节 `set_entries(month, changes, source)`；日志里"来自单格 / 粘贴 / 导入"照它写 |
| 3 | 期初累计数的"导入"没有用例 | 采纳"只有录入"，文件导入推迟（总纲 1.2） | 4.4 节只有录入，日志写"录入"，`tax_opening.source` 只会是 `typed` |
| 4 | 实发为负的提醒没有出口 | 采纳：`PeriodOutput` 不加字段，服务层按 `net_cents < 0` 生成提醒 | 3.5 节第 6 步、3.6 节的 `PayWarningView`（已进总纲 3.6） |
| 5 | 「不计发原因」加进字典合并清单会和封账触发器打架 | 采纳：那一行只改写编辑中月份的行（总纲 3.8） | 2.5 节（`REFERENCES` 每一行多一个附加条件） |
| 6 | 触发器的范围比总纲的字面严 | 采纳，连同"已封账不能改回编辑中"的触发器（总纲 2.7、3.1.11） | 1.2 节的 SQL 不用改：判断本来就是 `status <> 'open'`，`pay_period_locked_reopen` 保留 |
| 7 | 封账的先后顺序没有规定 | 采纳：总纲 1.5 第 9 条、补充口径 D、`close_check` 第 ⑦⑧ 条 | 4.8 节 `close_check` 第 8、9 条 |
| 8 | 年度薪酬算不算"公式项" | 采纳：来源是公式**或薪酬标准**的项目都由计算写入（总纲 3.1.6、3.6） | 3.5 节第 4 步 |
| 9 | `category` 的领域类型 | 采纳：`Option<NoTaxCategory>`，库里用空串表示"没有"（总纲 3.1.7） | 2.1 节的读写约定 |
| 10 | `close_check` 看不到封账说明 | 采纳：`close_check(month)` 的签名不变；第 ⑤ 条的文字写明"确实拿不到的，封账时在说明里写原因"，`close_period` 说明非空时这一条不算拦住 | 4.8 节 `close_check` 第 6 条、`close_period` 第 1 步 |
| 11 | `preview_sheet_import` 的结果不能直接交给 `set_entries` | 采纳：`EntryEditPreview.changes`，两种预览都把要去写的那一份带回来（总纲 3.6） | 4.2 节 `preview_entries`、4.9 节工资表模板导入 |
| 12 | 期初累计数的默认月份和保存后的提醒没有出口 | 采纳，结构略有不同：`tax_opening_drafts`、`TaxOpeningReport` 进总纲 3.6；提醒用带工号、姓名的 `TaxOpeningWarning`，不是本分册起初建议的 `Vec<(EmployeeId, String)>` | 4.4 节照总纲 3.6 的 `TaxOpeningDraft`、`TaxOpeningWarning`、`TaxOpeningReport` 写 |

本分册第一轮修订时比意见多走的四步——(a) 手工填的"其他扣除"项仍取各份快照；(b) 同一期前几笔少认领的扣除由后一笔补认领；(c) 起始月不晚于期初累计数截至月份的那一段不补扣；(d) `check_opening` 的个税参数按 `as_of_month` 那一期取——总纲 8.2 都采纳了，写进了 3.3 的 `TaxHistory` 注释、`extra_deduction_cents` 的注释、3.6 的 `save_tax_openings` 和 WP9 的验收。本分册的做法不变（3.4 节、4.4 节），第八节 C18 的"请财务确认"仍然有效。

## 一、迁移 004

### 1.1 文件与登记

- 新文件 `crates/hr-storage/migrations/004_payroll.sql`，在 `crates/hr-storage/src/migrate.rs:12-16` 的 `MIGRATIONS` 末尾加一行 `(4, include_str!("../migrations/004_payroll.sql"))`。只追加，不碰 001～003（`003_review_fixes.sql:4` 已经写明"以后的变化另写 004"）。
- 004 只建十张表、索引、约束和触发器，**没有一条 `INSERT`、`UPDATE`，不改一期任何一张表的结构和数据**（理由见 1.3、1.4）。
- 迁移在一个事务里完成（`crates/hr-storage/src/migrate.rs:39-57`：每个脚本 `execute_batch` 后写 `user_version`，全部做完才 `commit`）。草案里的触发器全部是 `CREATE TRIGGER`，放在同一个 `execute_batch` 里没有问题。

### 1.2 SQL 草案

字段、类型、默认值和总纲 3.1.1～3.1.10 **逐列对应**；列的注释是给读脚本的人看的，可以删。两处 `CHECK (amount_cents >= 0)` 是契约里写明"不能为负"的两张表（薪酬标准、扣除记录），这里顺手让库也拦一道；一期没有用过 CHECK，评审不要可以删掉，不影响任何函数。

```sql
-- 004：二期第 1 步"月度工资表"——十张表、索引和封账用的触发器。
-- 字段与 docs/phase2-dev-plan.md 第 3.1 节的契约逐列对应；要改字段先改契约。
-- 只追加：不改一期任何一张表的结构和数据。预置数据（工资项目、三种字典、五种操作类型）不写在这里，
-- 由 hr-app 的 seed.rs 每次启动按编码补齐；参数的参考值也不写进正式库，由使用者核对后保存。
-- 约定同一期（001_init.sql 文件头）：日期存 YYYY-MM-DD，年月存 YYYY-MM，金额存整数"分"（可空表示"没填"），
-- 布尔存 0/1，枚举存英文编码，结构化内容存 JSON 文本。作废不删除；唯一约束一律写成"未作废的里面唯一"。

-- ---------- 工资项目及其属性 ----------
CREATE TABLE pay_item (
    id                INTEGER PRIMARY KEY,
    -- 程序用的稳定编码，预置后不再改；界面上不显示
    code              TEXT NOT NULL UNIQUE,
    -- 列名，用 HR 的日常用语，可改
    name              TEXT NOT NULL,
    -- 种类：数据字典「工资项目类别」的编码（input / earning / deduction / subtotal / text）
    kind              TEXT NOT NULL,
    -- 数值来源：employee（档案）/ standard（薪酬标准）/ manual（手工）/ formula（公式）
    source            TEXT NOT NULL,
    -- 公式槽；非计算项为空
    formula           TEXT,
    in_gross          INTEGER NOT NULL DEFAULT 0,
    in_social_total   INTEGER NOT NULL DEFAULT 0,
    -- none / taxable / pre_tax_insurance / other_deduction
    tax_attribute     TEXT NOT NULL DEFAULT 'none',
    in_union_base     INTEGER NOT NULL DEFAULT 0,
    -- cent；yuan:half_up、yuan:floor、yuan:ceil；ten_yuan: 同样三种
    rounding          TEXT NOT NULL DEFAULT 'cent',
    -- 导出时对应现行表的列字母（B～W）；空表示不导出
    export_column     TEXT NOT NULL DEFAULT '',
    -- 导出时的表头文字；空着用 name。两个项目并成一列时由排在前的项目提供表头
    export_header     TEXT NOT NULL DEFAULT '',
    sort_order        INTEGER NOT NULL DEFAULT 0,
    -- active / inactive（停用；历史数据仍显示原名称）
    status            TEXT NOT NULL DEFAULT 'active',
    -- 预置且程序依赖的项目：不能停用
    builtin           INTEGER NOT NULL DEFAULT 0,
    note              TEXT NOT NULL DEFAULT '',
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL,
    created_by        TEXT NOT NULL DEFAULT '',
    updated_by        TEXT NOT NULL DEFAULT ''
);
-- 同一个公式在启用的项目里只能有一个，否则 J、R 就有两种算法
CREATE UNIQUE INDEX pay_item_formula_unique ON pay_item (formula)
    WHERE formula IS NOT NULL AND status = 'active';

-- ---------- 带生效日期的规则参数 ----------
CREATE TABLE pay_rule (
    id              INTEGER PRIMARY KEY,
    -- 参数的键，必须是 hr-domain 的 pay_rule::RULES 里登记过的
    rule_key        TEXT NOT NULL,
    -- 从哪个月起管用（YYYY-MM）
    effective_from  TEXT NOT NULL,
    -- 比例写成十进制小数文本（0.40），金额写成元（5000.00），结构化的写 JSON
    value_text      TEXT NOT NULL,
    note            TEXT NOT NULL DEFAULT '',
    voided          INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    created_by      TEXT NOT NULL DEFAULT '',
    updated_by      TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX pay_rule_version_unique ON pay_rule (rule_key, effective_from)
    WHERE voided = 0;
CREATE INDEX pay_rule_key ON pay_rule (rule_key);

-- ---------- 薪酬标准 ----------
CREATE TABLE salary_standard (
    id              INTEGER PRIMARY KEY,
    employee_id     INTEGER NOT NULL REFERENCES employee (id),
    -- annual（年薪制）/ monthly（固定月金额）
    method          TEXT NOT NULL,
    -- 生效月份，一律是某月的 1 日（YYYY-MM）
    effective_from  TEXT NOT NULL,
    -- 截止月份（含）；空表示一直有效
    effective_to    TEXT,
    -- 年薪制：年度薪酬；固定月金额：每月金额
    amount_cents    INTEGER NOT NULL CHECK (amount_cents >= 0),
    -- manual（手工登记或导入）/ early_retirement（办内退时自动生成）
    source          TEXT NOT NULL DEFAULT 'manual',
    note            TEXT NOT NULL DEFAULT '',
    voided          INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    created_by      TEXT NOT NULL DEFAULT '',
    updated_by      TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX salary_standard_from_unique ON salary_standard (employee_id, effective_from)
    WHERE voided = 0;
CREATE INDEX salary_standard_employee ON salary_standard (employee_id);

-- ---------- 工资月份 ----------
CREATE TABLE pay_period (
    id                  INTEGER PRIMARY KEY,
    -- 劳动对应的月份，一月一期（YYYY-MM）
    month               TEXT NOT NULL UNIQUE,
    planned_pay_date    TEXT NOT NULL,
    -- 和计划的不一样时在封账后更正；没更正过为空
    actual_pay_date     TEXT,
    -- 税款所属期（YYYY-MM）
    tax_period          TEXT NOT NULL,
    -- open（编辑中）/ closed（已封账）/ voided（误建作废）
    status              TEXT NOT NULL DEFAULT 'open',
    void_reason         TEXT NOT NULL DEFAULT '',
    voided_at           TEXT NOT NULL DEFAULT '',
    voided_by           TEXT NOT NULL DEFAULT '',
    calculated_at       TEXT,
    calculated_by       TEXT NOT NULL DEFAULT '',
    -- 最近一次计算用到的参数版本（键 → 生效月份和值，JSON）；封账时定稿
    rule_versions_json  TEXT NOT NULL DEFAULT '',
    closed_at           TEXT NOT NULL DEFAULT '',
    closed_by           TEXT NOT NULL DEFAULT '',
    close_note          TEXT NOT NULL DEFAULT '',
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL,
    created_by          TEXT NOT NULL DEFAULT '',
    updated_by          TEXT NOT NULL DEFAULT ''
);
CREATE INDEX pay_period_tax ON pay_period (tax_period);
CREATE INDEX pay_period_status ON pay_period (status);

-- ---------- 每个工资月份里的人员名单 ----------
CREATE TABLE pay_member (
    id                INTEGER PRIMARY KEY,
    period_id         INTEGER NOT NULL REFERENCES pay_period (id),
    employee_id       INTEGER NOT NULL REFERENCES employee (id),
    -- annual / monthly
    pay_method        TEXT NOT NULL,
    included          INTEGER NOT NULL DEFAULT 1,
    -- 不计发的原因，存数据字典「不计发原因」的编码
    off_reason        TEXT NOT NULL DEFAULT '',
    off_note          TEXT NOT NULL DEFAULT '',
    -- rule（按状态的规则带出）/ manual（手工加入）
    joined_by         TEXT NOT NULL DEFAULT 'rule',
    -- 还在名单里；"重新取名单"后不再符合条件的人置 0，不删除
    active            INTEGER NOT NULL DEFAULT 1,
    -- 取名单时算出的"这个月月末所在的部门"
    department_id     INTEGER REFERENCES department (id),
    -- 本期在扣缴端算出的税额；没录为空
    agent_tax_cents   INTEGER,
    agent_tax_at      TEXT NOT NULL DEFAULT '',
    agent_tax_by      TEXT NOT NULL DEFAULT '',
    -- typed / imported
    agent_tax_source  TEXT NOT NULL DEFAULT '',
    negative_note     TEXT NOT NULL DEFAULT '',
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL,
    updated_by        TEXT NOT NULL DEFAULT '',
    UNIQUE (period_id, employee_id)
);
CREATE INDEX pay_member_employee ON pay_member (employee_id);

-- ---------- 每人每项的金额 ----------
CREATE TABLE pay_entry (
    id                INTEGER PRIMARY KEY,
    member_id         INTEGER NOT NULL REFERENCES pay_member (id),
    item_id           INTEGER NOT NULL REFERENCES pay_item (id),
    -- 生效的值
    amount_cents      INTEGER,
    -- 系统自己算出来的数；只有被手工改过的计算项才和 amount_cents 不同
    system_cents      INTEGER,
    -- 文字项（备注）的内容
    text_value        TEXT NOT NULL DEFAULT '',
    -- manual / calculated / override
    origin            TEXT NOT NULL DEFAULT 'manual',
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL,
    created_by        TEXT NOT NULL DEFAULT '',
    updated_by        TEXT NOT NULL DEFAULT '',
    UNIQUE (member_id, item_id)
);

-- ---------- 一次性发放、补发补扣、税款差额 ----------
CREATE TABLE pay_adjustment (
    id                  INTEGER PRIMARY KEY,
    -- 发放在哪个工资月份（必须是编辑中的月份）
    period_id           INTEGER NOT NULL REFERENCES pay_period (id),
    employee_id         INTEGER NOT NULL REFERENCES employee (id),
    -- one_off / back_pay / back_deduct / tax_difference（税款差额：封账后才发现的税额差异，补充口径 C）
    kind                TEXT NOT NULL,
    -- 带符号：正数是发，负数是扣（税款差额正数是退还多扣的税款，负数是补收少扣的税款）
    amount_cents        INTEGER NOT NULL,
    -- merged（并入当月）/ separate（单独计税）/ none（不计税；税款差额固定是 none）
    tax_method          TEXT NOT NULL,
    -- 不计税时的名目：reissue / refund_tax / collect_tax / arrears
    category            TEXT NOT NULL DEFAULT '',
    in_gross            INTEGER NOT NULL DEFAULT 0,
    in_union_base       INTEGER NOT NULL DEFAULT 0,
    reason              TEXT NOT NULL,
    -- 关联的原月份；补发、补扣、税款差额必填（税款差额必须是一个已封账的月份）；一次性发放可空
    origin_period_id    INTEGER REFERENCES pay_period (id),
    voided              INTEGER NOT NULL DEFAULT 0,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL,
    created_by          TEXT NOT NULL DEFAULT '',
    updated_by          TEXT NOT NULL DEFAULT ''
);
CREATE INDEX pay_adjustment_period ON pay_adjustment (period_id);
CREATE INDEX pay_adjustment_employee ON pay_adjustment (employee_id);
CREATE INDEX pay_adjustment_origin ON pay_adjustment (origin_period_id);

-- ---------- 专项附加扣除、其他扣除 ----------
CREATE TABLE tax_deduction (
    id              INTEGER PRIMARY KEY,
    employee_id     INTEGER NOT NULL REFERENCES employee (id),
    -- 数据字典「扣除项目」的编码
    kind            TEXT NOT NULL,
    -- 每月扣除金额
    amount_cents    INTEGER NOT NULL CHECK (amount_cents >= 0),
    -- 起始的税款所属期（YYYY-MM）
    start_month     TEXT NOT NULL,
    -- 结束的税款所属期（含）；空表示一直有效
    end_month       TEXT,
    note            TEXT NOT NULL DEFAULT '',
    voided          INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    created_by      TEXT NOT NULL DEFAULT '',
    updated_by      TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX tax_deduction_from_unique ON tax_deduction (employee_id, kind, start_month)
    WHERE voided = 0;
CREATE INDEX tax_deduction_employee ON tax_deduction (employee_id);

-- ---------- 个税期初累计数 ----------
CREATE TABLE tax_opening (
    id                                  INTEGER PRIMARY KEY,
    employee_id                         INTEGER NOT NULL REFERENCES employee (id),
    tax_year                            INTEGER NOT NULL,
    -- 截至哪个税款所属期（含这一期，YYYY-MM）
    as_of_month                         TEXT NOT NULL,
    cumulative_income_cents             INTEGER NOT NULL DEFAULT 0,
    cumulative_special_deduction_cents  INTEGER NOT NULL DEFAULT 0,
    cumulative_extra_deduction_cents    INTEGER NOT NULL DEFAULT 0,
    cumulative_tax_cents                INTEGER NOT NULL DEFAULT 0,
    -- 截至这一期的任职受雇月份数
    months_employed                     INTEGER NOT NULL DEFAULT 0,
    -- typed / imported
    source                              TEXT NOT NULL DEFAULT 'typed',
    note                                TEXT NOT NULL DEFAULT '',
    created_at                          TEXT NOT NULL,
    updated_at                          TEXT NOT NULL,
    created_by                          TEXT NOT NULL DEFAULT '',
    updated_by                          TEXT NOT NULL DEFAULT '',
    UNIQUE (employee_id, tax_year)
);

-- ---------- 封账月份的快照 ----------
CREATE TABLE pay_snapshot (
    id                INTEGER PRIMARY KEY,
    period_id         INTEGER NOT NULL REFERENCES pay_period (id),
    employee_id       INTEGER NOT NULL REFERENCES employee (id),
    -- 算这个人用到的全部输入，自包含
    document_json     TEXT NOT NULL,
    -- 封账那一刻他的每一项金额
    result_json       TEXT NOT NULL,
    -- 封账以后追加的记录（JSON 数组），只往里加
    appendix_json     TEXT NOT NULL DEFAULT '[]',
    taken_at          TEXT NOT NULL,
    taken_by          TEXT NOT NULL,
    UNIQUE (period_id, employee_id)
);
CREATE INDEX pay_snapshot_employee ON pay_snapshot (employee_id);

-- ---------- 封账用的触发器（红线 4 的第二道防线） ----------
-- 名单、工资表、补差记录：所属月份不是"编辑中"时，插入、修改、删除一律拒绝。
-- pay_entry 经 pay_member 找所属月份；pay_adjustment.origin_period_id 指向的原月份不受影响。
CREATE TRIGGER pay_member_locked_insert BEFORE INSERT ON pay_member
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id = NEW.period_id AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_member_locked_update BEFORE UPDATE ON pay_member
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id IN (OLD.period_id, NEW.period_id) AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_member_locked_delete BEFORE DELETE ON pay_member
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id = OLD.period_id AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_entry_locked_insert BEFORE INSERT ON pay_entry
WHEN EXISTS (SELECT 1 FROM pay_member AS m JOIN pay_period AS p ON p.id = m.period_id
             WHERE m.id = NEW.member_id AND p.status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_entry_locked_update BEFORE UPDATE ON pay_entry
WHEN EXISTS (SELECT 1 FROM pay_member AS m JOIN pay_period AS p ON p.id = m.period_id
             WHERE m.id IN (OLD.member_id, NEW.member_id) AND p.status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_entry_locked_delete BEFORE DELETE ON pay_entry
WHEN EXISTS (SELECT 1 FROM pay_member AS m JOIN pay_period AS p ON p.id = m.period_id
             WHERE m.id = OLD.member_id AND p.status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_adjustment_locked_insert BEFORE INSERT ON pay_adjustment
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id = NEW.period_id AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_adjustment_locked_update BEFORE UPDATE ON pay_adjustment
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id IN (OLD.period_id, NEW.period_id) AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER pay_adjustment_locked_delete BEFORE DELETE ON pay_adjustment
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id = OLD.period_id AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

-- 快照：不往已封账的月份里追加行，也不删除任何一行；UPDATE 放行，因为要往 appendix_json 里追加
CREATE TRIGGER pay_snapshot_locked_insert BEFORE INSERT ON pay_snapshot
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id = NEW.period_id AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '已封账月份的快照不能追加');
END;

CREATE TRIGGER pay_snapshot_locked_delete BEFORE DELETE ON pay_snapshot
BEGIN
    SELECT RAISE(ABORT, '快照不能删除');
END;

-- 封账不可逆：已封账的月份不能改回编辑中（契约没要求这一条，评审可删）
CREATE TRIGGER pay_period_locked_reopen BEFORE UPDATE OF status ON pay_period
WHEN OLD.status = 'closed' AND NEW.status <> 'closed'
BEGIN
    SELECT RAISE(ABORT, '已封账的工资月份不能改回编辑中');
END;
```

**草案试跑的范围**（2026-12-21 第一次跑 62 项；2026-12-22 加了 `export_header` 列之后重跑 65 项）：把上面的草案原样存成文件，用 `py -I check_004.py 001_init.sql 004_payroll_draft.sql`（Python 3.14.2 自带的 SQLite 3.50.4，内存库，先执行一期的 001 再执行草案），全部通过：十张表和十二个触发器都建出来、一期的表还在；每个唯一约束（含"未作废的里面唯一"和"启用的项目里公式唯一"）、两个 CHECK、外键（引用不存在的员工、项目、月份被拒）；`pay_item.export_header`、`export_column` 默认是空串、写了读回一样；已封账月份上三张表的插入、修改、删除都被拒且原因是触发器的那句话，编辑中的月份不受影响，已作废的月份同样被拒；`INSERT … ON CONFLICT DO UPDATE` 的冲突更新也被拦（说明 UPSERT 会触发 UPDATE 触发器，重算时用的写法靠得住）；挂在编辑中月份、原月份已封账的补差能写；快照在封账前能写、写入后能改、不能删、不能往已封账月份追加；已封账不能改回编辑中，更正发放日期放行。**没有验证的**：项目实际用的是 `rusqlite 0.44.0`（`bundled`）带的 SQLite 3.55.0（根 `Cargo.toml:55`；`libsqlite3-sys-0.41.0` 的 `sqlite3.c:470`），本机没有用它跑过（任务不允许运行 cargo）；WP2 做完后存储层测试要在它上面再跑一遍。脚本和草案放在仓库外的 `%TEMP%\hr_sys_service_doc_py\`、`%TEMP%\hr_sys_service_doc\`，不进仓库。

**触发器里几处写法的用意**：

- 三张表的九个触发器用同一句话 `这个工资月份已封账或已作废，不能再修改`，`repo/pay.rs` 里放一个同文字的常量，`is_locked_period` 用"包含这句话"识别（2.4 节）；存储层测试断言迁移脚本里含有这个常量（同一期 `the_transition_table_literals_in_migration_003_match_the_domain` 的做法，`crates/hr-storage/src/migrate.rs:99-111`）。
- 判断写成 `status <> 'open'` 而不是 `= 'closed'`（0.2 第 6 条）：误建作废的月份留着名单和手工项，也不该再被改。
- `pay_entry` 的 UPDATE 触发器同时看 `OLD.member_id` 和 `NEW.member_id`：把一格从编辑中的月份挪到已封账月份也不行。仓储的修改函数本来就不改 `member_id`、`item_id`（2.1 节）。
- 封账的写入顺序是"写结果 → 写快照 → 改状态"（总纲 2.7），快照在状态还是 `open` 时写入，不会被自己拦住。

### 1.3 初始数据：一条都不写，留给使用者填

004 **不写任何数据行**。理由分两类：

- **参数的现值（预扣率表、减除费用、扣除标准、三个比例、工会经费四个参数、折算规则、发薪日）不进正式库**（总纲 1.5 第 1 条）。它们是政策数据和单位自己的做法，`AGENTS.md` 第 7 节要求业务口径先核对、不得自行假设；二期方案 5.4 列的参考值"录入前仍请财务对照现行文件核一遍"；工会经费的现值待问题 11 书面确认；发薪日、"当月发还是次月发"（问题 22）总纲写明"不替使用者猜"。参考值只放在代码里（`pay_rule::default_value`，`domain.md`），供"按现行工资表填入""按现行政策填入"两个按钮用；正式库里由使用者点按钮、核对后保存。这和一期法定退休年龄表的做法一样（系统默认是空的，`AGENTS.md` 第 0 节）。还有一个实际的原因：参数带生效月份，凭猜测写进去的一版带着错误的生效月份，以后"旧的一年一版、新的一年一版"就对不上了。
- **工资项目、三种新字典、五种新操作类型不走迁移**（总纲 2.5、1.5 第 2 条）。工资项目是结构不是参数，程序每次启动按编码把缺的预置项目补上，已有的（改过名、调过顺序的）一律不动——迁移只能跑一次，做不了"补缺不覆盖"。做法见 1.4 节。

演示库另算：示例数据直接把参考值填上（第六节），否则演示版一点"计算"就报"还没有设置××"。正式库里第一次计算时缺哪一项，`pay_rule::resolve` 报"还没有设置「固定工资比例」，请到工资规则里填入并核对"（总纲 2.4），服务层不替它填。

### 1.4 对一期的表和代码的改动

**一期 的表：一张都不改。** 004 里没有 `ALTER TABLE`，没有针对旧表的 `UPDATE`。二期挂在「在岗状态」取值上的"工资口径"是字典取值属性 JSON 里多一项（`ItemAttrs.pay`，`crates/hr-domain/src/model.rs:188-195`），不是表结构；老库里存的属性 JSON 没有这一项，serde 读成 `None`，再按编码兜底（总纲 3.2 的 `default_policy`）。

**要改的一期代码（都在 WP2、WP4 的归属里）：**

| 文件 | 改什么 |
|---|---|
| `crates/hr-storage/src/migrate.rs:12-16` | `MIGRATIONS` 加第 4 行 |
| `crates/hr-storage/src/repo/mod.rs:9-13` | 加 `pub mod pay;` |
| `crates/hr-storage/src/lib.rs:301-403` | 照 `storage_methods!` 的写法给 `pay` 模块加"读"和"写"两组转调（2.2 节末尾） |
| `crates/hr-storage/src/repo/dict.rs:26-64` | `REFERENCES` 加两行，并给每一行加"附加条件"（2.5 节） |
| `crates/hr-app/src/seed.rs:128-418`（`types()`） | 加三种字典（`pay_item_category` 系统内置、`deduction_kind` 和 `pay_off_reason` 预置可改）和五种操作类型（总纲 3.8）；同文件 `insert_missing`（`:446-495`）之外新增一个补齐工资项目的函数 |
| `crates/hr-app/src/service.rs:413-415` | `open_with` 里 `seed::top_up` 之后调用补齐工资项目的函数（放进 `top_up` 里就不用改这一行，二选一，WP4 定） |

**补齐工资项目的做法（WP4，清单以总纲 3.4 为准）**：`seed.rs` 里照 `types()` 的写法加一张静态清单（编码、预置列名、种类、来源、公式槽、四个属性、取整方式、导出列，顺序就是 `sort_order`；`export_header` 预置时一律留空，总纲 3.4），补齐函数每次启动执行：读出 `repo::pay::pay_items`，清单里有而库里没有的编码才 `insert_pay_item`；已有的不动（改过名、调过顺序、改过属性的都保留）。它依赖 `hr-domain` 的编码常量 `codes::pay_item::*`（WP1），所以 WP4 排在 WP1、WP2 之后（总纲 4.4）。`crates/hr-app/src/seed.rs:544-569` 的"程序依赖的字典都预置了"测试要把三种新字典加进清单；`crates/hr-app/tests/service.rs:145-177` 断言的 20 种字典改成 23。

### 1.5 迁移前自动备份：沿用一期，一行不用改

- 调用位置：`Storage::open`（`crates/hr-storage/src/lib.rs:85-128`）。它先看库的结构版本，发现有待执行的迁移、而且库不是空库时，先 `backup_into(.., backup::PREFIX_PRE_MIGRATE, ..)`（`:113-124`；前缀 `pre-migrate-` 在 `crates/hr-storage/src/backup.rs:19`），备份做不成就带着错误返回、不往下迁移；然后 `migrate::apply`。004 只是被 `MIGRATIONS` 多带进来的一段脚本，自动享受这一套。
- 程序的入口都经过它：`HrService::open` → `open_with` → `Storage::open`（`crates/hr-app/src/service.rs:387-412`）。演示版补缺用的 `cargo run -p hr-app --example sample_db -- <目录> --top-up` 也先 `HrService::open`（`crates/hr-app/examples/sample_db.rs:21-23`），所以现在的演示库（结构版本 3）会在补缺之前先得到一份 `pre-migrate-` 备份，补缺自己再做一份 `before-import-` 备份（`crates/hr-app/src/service.rs:445-454`）。
- 用备份恢复时：`Storage::restore` 用备份覆盖之后直接 `migrate::apply`（`crates/hr-storage/src/lib.rs:189-204`），不再单独做迁移前的备份——恢复之前的那份 `before-restore-` 备份就是回退的办法（`crates/hr-app/src/system.rs:289-315`）。把结构版本 3 的备份恢复到新程序里，004 会在这一步执行。
- 结构版本变新之后旧版本的程序打不开新库（`StorageError::NewerSchema`，`crates/hr-storage/src/lib.rs:100-103`），回退办法见总纲 7.3。

### 1.6 会被 004 打破的一期测试

| 测试 | 现在断言什么 | 怎么改 |
|---|---|---|
| `crates/hr-storage/tests/storage.rs:413-423`（`migration_003_gives_retired_people_their_own_status_and_refreshes_the_untouched_flow_table`） | 从 002 升上来 `report.migrated == [3]` | 改成 `[3, 4]`，不删断言（总纲 5.2 对 WP2 的要求） |
| 同文件 `:228-249`（`a_fresh_database_is_created_with_every_table`） | 表名"包含"清单 | 加十张新表 |
| 同文件 `:491-511`（`migration_003_leaves_a_flow_table_the_user_changed_alone`） | 只看流转表的值 | 不用改 |
| `crates/hr-app/tests/service.rs:145-177` | 预置 20 种字典 | 改成 23（WP4） |
| `crates/hr-app/src/seed.rs:544-569` | 程序依赖的字典都预置了 | 清单加三种新字典（WP4） |

另加两个新的迁移测试（第七节）：从 003 的库升级后备份在、旧表旧数据不变、十张新表是空的；新建库一次升到 4。

## 二、仓储：`crates/hr-storage/src/repo/pay.rs`

### 2.1 写法约定（照一期）

- 每个函数都是接受 `&Connection` 的自由函数，`Storage` 上的同名方法只是转调（`crates/hr-storage/src/repo/mod.rs:1-10`、`lib.rs:270-299` 的 `storage_methods!`：只读的拿 `&self`，写入的拿 `&mut self`）。事务对象 `&Transaction` 也能直接传进去，所以**仓储函数自己不开事务**——要把几步写入放进一个事务由服务层用 `HrService::transaction` 做（`crates/hr-app/src/service.rs:490-499`）。一期只有 `merge_dict_item` 自己开事务、另给一个 `_in` 版本（`crates/hr-storage/src/repo/dict.rs:229-251`），本模块不需要这种对。
- 只做"存进去、读出来"，不做业务校验（`repo/mod.rs:6`）。数据库自己拦的只有：外键（打开库时外键检查是开着的，`lib.rs:98`）、唯一约束、两个 CHECK、封账触发器。
- 每张表一个 `*_COLUMNS` 常量和一个 `fn *_row(row: &Row) -> rusqlite::Result<T>` 读行函数；布尔用 `flag`，非负整数用 `unsigned`，日期用 `day` / `required_day` / `day_text`（`repo/mod.rs:57-106`）。`PayMonth`、`TaxPeriod` 是新类型，本模块加两个私有的小函数把 `YYYY-MM` 文本读成它们：可空列读不出来当没有，必填列读不出来报 `InvalidColumnType`（同 `required_day` 的写法，`:82-91`）。
- 枚举用领域层的 `parse`（认不出的编码由领域层决定兜底值）；`formula`、`category` 这类可空的枚举列按"空串或 NULL ↔ 没有"读写（0.2 第 9 条）。
- 新增的函数回填编号（`conn.last_insert_rowid()`），修改的函数用 `ensure_affected`（一行都没改就是 `StorageError::NotFound`，`repo/mod.rs:49-55`）。时间戳和操作人由调用方传入（`at`、`by`），仓储不读时钟；一期把创建时间和修改时间写成同一个参数（`crates/hr-storage/src/repo/records.rs:65-69` 的 `?7, ?7, ?8, ?8`），照做。
- 修改函数**不改**主键、外键（`period_id`、`employee_id`、`member_id`、`item_id`、`rule_key`）和 `created_*`。
- **没有删除函数**（红线 2）：名单用 `active = 0`，其余用 `voided`；清空一格是把 `amount_cents` 改成 NULL。触发器拦 DELETE 只是最后一道防线。
- 结构体的字段和总纲 3.1 的列一一对应（含创建、修改时间和操作人；`pay_member` 没有 `created_by`、`pay_snapshot` 只有 `taken_*`）。一期的从表结构体不带时间（`Contract`，`crates/hr-domain/src/model.rs:350-363`）；WP1 如果照那个样子省掉这几列，写入函数照旧用 `at`、`by` 填，读行函数不读它们即可，下面的签名不变。

### 2.2 函数清单

```rust
// ---------- pay_item：工资项目及其属性 ----------
/// 全部工资项目（含停用的），按显示顺序。
pub fn pay_items(conn: &Connection) -> Result<Vec<PayItem>, StorageError>;
pub fn pay_item(conn: &Connection, id: PayItemId) -> Result<Option<PayItem>, StorageError>;
/// 新增，编号回填到 `item.id`。编码重复、同一个公式已有启用的项目时是唯一约束错误，服务层转成看得懂的话。
pub fn insert_pay_item(conn: &Connection, item: &mut PayItem, at: &str, by: &str) -> Result<(), StorageError>;
/// 修改。编码、种类、来源、公式能不能改由服务层管，这里都写。
pub fn update_pay_item(conn: &Connection, item: &PayItem, at: &str, by: &str) -> Result<(), StorageError>;

// ---------- pay_rule：带生效日期的规则参数 ----------
/// 全部版本（含作废的），按键、生效月份排列。
pub fn pay_rules(conn: &Connection) -> Result<Vec<PayRule>, StorageError>;
pub fn pay_rule(conn: &Connection, id: PayRuleId) -> Result<Option<PayRule>, StorageError>;
pub fn insert_pay_rule(conn: &Connection, rule: &mut PayRule, at: &str, by: &str) -> Result<(), StorageError>;
pub fn update_pay_rule(conn: &Connection, rule: &PayRule, at: &str, by: &str) -> Result<(), StorageError>;
/// 作废一版（登记错了的版本）。
pub fn void_pay_rule(conn: &Connection, id: PayRuleId, at: &str, by: &str) -> Result<(), StorageError>;

// ---------- salary_standard：薪酬标准 ----------
/// `employee` 为 `None` 时取所有人的；默认不含作废的。按员工、生效月份排列。
pub fn salary_standards(conn: &Connection, employee: Option<EmployeeId>, include_voided: bool)
    -> Result<Vec<SalaryStandard>, StorageError>;
pub fn salary_standard(conn: &Connection, id: SalaryStandardId) -> Result<Option<SalaryStandard>, StorageError>;
pub fn insert_salary_standard(conn: &Connection, standard: &mut SalaryStandard, at: &str, by: &str) -> Result<(), StorageError>;
pub fn update_salary_standard(conn: &Connection, standard: &SalaryStandard, at: &str, by: &str) -> Result<(), StorageError>;
pub fn void_salary_standard(conn: &Connection, id: SalaryStandardId, at: &str, by: &str) -> Result<(), StorageError>;

// ---------- pay_period：工资月份 ----------
/// 全部月份（含已作废的），新的在前。
pub fn pay_periods(conn: &Connection) -> Result<Vec<PayPeriod>, StorageError>;
pub fn pay_period(conn: &Connection, id: PayPeriodId) -> Result<Option<PayPeriod>, StorageError>;
pub fn pay_period_by_month(conn: &Connection, month: PayMonth) -> Result<Option<PayPeriod>, StorageError>;
/// 月份最大的那一个（含已作废的）；"新建月份只能建在最后一个之后"用它判断。
pub fn last_pay_period(conn: &Connection) -> Result<Option<PayPeriod>, StorageError>;
/// 落在同一个税款所属期的全部月份（任何状态），工资月份从小到大。装配个税累计、税额核对都用它。
pub fn pay_periods_in_tax_period(conn: &Connection, tax_period: TaxPeriod) -> Result<Vec<PayPeriod>, StorageError>;
pub fn insert_pay_period(conn: &Connection, period: &mut PayPeriod, at: &str, by: &str) -> Result<(), StorageError>;
/// 改发放日期、税款所属期、状态、计算时间、参数版本、封账信息（一揽子写）。
pub fn update_pay_period(conn: &Connection, period: &PayPeriod, at: &str, by: &str) -> Result<(), StorageError>;

// ---------- pay_member：每个月份的名单 ----------
/// 这个月的全部名单（含 active = 0 的），按编号。
pub fn pay_members(conn: &Connection, period_id: PayPeriodId) -> Result<Vec<PayMember>, StorageError>;
pub fn pay_member(conn: &Connection, id: PayMemberId) -> Result<Option<PayMember>, StorageError>;
pub fn pay_member_of(conn: &Connection, period_id: PayPeriodId, employee: EmployeeId) -> Result<Option<PayMember>, StorageError>;
pub fn insert_pay_member(conn: &Connection, member: &mut PayMember, at: &str, by: &str) -> Result<(), StorageError>;
pub fn update_pay_member(conn: &Connection, member: &PayMember, at: &str, by: &str) -> Result<(), StorageError>;

// ---------- pay_entry：每人每项的金额 ----------
/// 一次取出整个月份的全部格子（经 pay_member 找），按名单编号、项目编号。装配输入、算合计都只用这一次查询。
pub fn pay_entries(conn: &Connection, period_id: PayPeriodId) -> Result<Vec<PayEntry>, StorageError>;
pub fn pay_entries_of(conn: &Connection, member_id: PayMemberId) -> Result<Vec<PayEntry>, StorageError>;
pub fn insert_pay_entry(conn: &Connection, entry: &mut PayEntry, at: &str, by: &str) -> Result<(), StorageError>;
pub fn update_pay_entry(conn: &Connection, entry: &PayEntry, at: &str, by: &str) -> Result<(), StorageError>;
/// 批量写入（重算用）：`member_id`、`item_id` 相同算同一格，有就改、没有就加。
/// 一条 `INSERT … ON CONFLICT (member_id, item_id) DO UPDATE`，只改金额、系统数、文字、来源和修改时间、修改人。
pub fn upsert_pay_entries(conn: &Connection, entries: &[PayEntry], at: &str, by: &str) -> Result<(), StorageError>;

// ---------- pay_adjustment：一次性发放、补发补扣、税款差额 ----------
/// 按月份、按人筛（`None` 不限）；默认不含作废的。按登记先后。
pub fn pay_adjustments(conn: &Connection, period: Option<PayPeriodId>, employee: Option<EmployeeId>, include_voided: bool)
    -> Result<Vec<PayAdjustment>, StorageError>;
pub fn pay_adjustment(conn: &Connection, id: PayAdjustmentId) -> Result<Option<PayAdjustment>, StorageError>;
pub fn insert_pay_adjustment(conn: &Connection, adjustment: &mut PayAdjustment, at: &str, by: &str) -> Result<(), StorageError>;
pub fn update_pay_adjustment(conn: &Connection, adjustment: &PayAdjustment, at: &str, by: &str) -> Result<(), StorageError>;
pub fn void_pay_adjustment(conn: &Connection, id: PayAdjustmentId, at: &str, by: &str) -> Result<(), StorageError>;
/// 挂在这几个原月份上的、没作废的"税款差额"（kind = tax_difference，origin_period_id 在清单里），
/// 而且它自己所在的月份没有作废——装配个税累计时用它更正原月份的已预扣税额（3.4 节第 3 步；总纲 3.1.7）。
/// 一次取齐，装配一个月只查一次。按登记先后。
pub fn tax_differences_for_origins(conn: &Connection, origin_period_ids: &[PayPeriodId]) -> Result<Vec<PayAdjustment>, StorageError>;

// ---------- tax_deduction：专项附加扣除、其他扣除 ----------
pub fn tax_deductions(conn: &Connection, employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<TaxDeduction>, StorageError>;
pub fn tax_deduction(conn: &Connection, id: TaxDeductionId) -> Result<Option<TaxDeduction>, StorageError>;
pub fn insert_tax_deduction(conn: &Connection, record: &mut TaxDeduction, at: &str, by: &str) -> Result<(), StorageError>;
pub fn update_tax_deduction(conn: &Connection, record: &TaxDeduction, at: &str, by: &str) -> Result<(), StorageError>;
pub fn void_tax_deduction(conn: &Connection, id: TaxDeductionId, at: &str, by: &str) -> Result<(), StorageError>;

// ---------- tax_opening：个税期初累计数 ----------
/// 某个纳税年度的全部人，按员工编号。
pub fn tax_openings(conn: &Connection, tax_year: i16) -> Result<Vec<TaxOpening>, StorageError>;
pub fn tax_opening(conn: &Connection, employee: EmployeeId, tax_year: i16) -> Result<Option<TaxOpening>, StorageError>;
pub fn insert_tax_opening(conn: &Connection, record: &mut TaxOpening, at: &str, by: &str) -> Result<(), StorageError>;
/// 录错了直接改这一条（它不是流水，没有作废）。
pub fn update_tax_opening(conn: &Connection, record: &TaxOpening, at: &str, by: &str) -> Result<(), StorageError>;

// ---------- pay_snapshot：封账月份的快照 ----------
/// 某个月份的全部快照，按名单编号。
pub fn pay_snapshots(conn: &Connection, period_id: PayPeriodId) -> Result<Vec<PaySnapshot>, StorageError>;
pub fn pay_snapshot(conn: &Connection, period_id: PayPeriodId, employee: EmployeeId) -> Result<Option<PaySnapshot>, StorageError>;
pub fn insert_pay_snapshot(conn: &Connection, snapshot: &mut PaySnapshot) -> Result<(), StorageError>;
/// 往 appendix_json 里追加之后的回写——快照唯一允许的修改。
pub fn update_snapshot_appendix(conn: &Connection, id: SnapshotId, appendix_json: &str) -> Result<(), StorageError>;

// ---------- 封账拦截的识别 ----------
/// 触发器拒绝写入时说的那句话，和 004 里的文字一字不差（存储层测试盯着）。
pub const PERIOD_LOCKED_MESSAGE: &str = "这个工资月份已封账或已作废，不能再修改";
/// 这个存储错误是不是封账触发器拒绝的。
pub fn is_locked_period(err: &StorageError) -> bool;
```

`Storage` 上照 `storage_methods!` 加两组转调（`crates/hr-storage/src/lib.rs` 文件末尾）：

```rust
storage_methods!(read pay => {
    fn pay_items() -> Result<Vec<PayItem>, StorageError>;
    fn pay_item(id: PayItemId) -> Result<Option<PayItem>, StorageError>;
    fn pay_rules() -> Result<Vec<PayRule>, StorageError>;
    fn pay_rule(id: PayRuleId) -> Result<Option<PayRule>, StorageError>;
    fn salary_standards(employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<SalaryStandard>, StorageError>;
    fn salary_standard(id: SalaryStandardId) -> Result<Option<SalaryStandard>, StorageError>;
    fn pay_periods() -> Result<Vec<PayPeriod>, StorageError>;
    fn pay_period(id: PayPeriodId) -> Result<Option<PayPeriod>, StorageError>;
    fn pay_period_by_month(month: PayMonth) -> Result<Option<PayPeriod>, StorageError>;
    fn last_pay_period() -> Result<Option<PayPeriod>, StorageError>;
    fn pay_periods_in_tax_period(tax_period: TaxPeriod) -> Result<Vec<PayPeriod>, StorageError>;
    fn pay_members(period_id: PayPeriodId) -> Result<Vec<PayMember>, StorageError>;
    fn pay_member(id: PayMemberId) -> Result<Option<PayMember>, StorageError>;
    fn pay_member_of(period_id: PayPeriodId, employee: EmployeeId) -> Result<Option<PayMember>, StorageError>;
    fn pay_entries(period_id: PayPeriodId) -> Result<Vec<PayEntry>, StorageError>;
    fn pay_entries_of(member_id: PayMemberId) -> Result<Vec<PayEntry>, StorageError>;
    fn pay_adjustments(period: Option<PayPeriodId>, employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<PayAdjustment>, StorageError>;
    fn pay_adjustment(id: PayAdjustmentId) -> Result<Option<PayAdjustment>, StorageError>;
    fn tax_differences_for_origins(origin_period_ids: &[PayPeriodId]) -> Result<Vec<PayAdjustment>, StorageError>;
    fn tax_deductions(employee: Option<EmployeeId>, include_voided: bool) -> Result<Vec<TaxDeduction>, StorageError>;
    fn tax_deduction(id: TaxDeductionId) -> Result<Option<TaxDeduction>, StorageError>;
    fn tax_openings(tax_year: i16) -> Result<Vec<TaxOpening>, StorageError>;
    fn tax_opening(employee: EmployeeId, tax_year: i16) -> Result<Option<TaxOpening>, StorageError>;
    fn pay_snapshots(period_id: PayPeriodId) -> Result<Vec<PaySnapshot>, StorageError>;
    fn pay_snapshot(period_id: PayPeriodId, employee: EmployeeId) -> Result<Option<PaySnapshot>, StorageError>;
});
storage_methods!(write pay => {
    fn insert_pay_item(item: &mut PayItem, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_item(item: &PayItem, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_rule(rule: &mut PayRule, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_rule(rule: &PayRule, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_pay_rule(id: PayRuleId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_salary_standard(standard: &mut SalaryStandard, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_salary_standard(standard: &SalaryStandard, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_salary_standard(id: SalaryStandardId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_period(period: &mut PayPeriod, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_period(period: &PayPeriod, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_member(member: &mut PayMember, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_member(member: &PayMember, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_entry(entry: &mut PayEntry, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_entry(entry: &PayEntry, at: &str, by: &str) -> Result<(), StorageError>;
    fn upsert_pay_entries(entries: &[PayEntry], at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_adjustment(adjustment: &mut PayAdjustment, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_pay_adjustment(adjustment: &PayAdjustment, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_pay_adjustment(id: PayAdjustmentId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_tax_deduction(record: &mut TaxDeduction, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_tax_deduction(record: &TaxDeduction, at: &str, by: &str) -> Result<(), StorageError>;
    fn void_tax_deduction(id: TaxDeductionId, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_tax_opening(record: &mut TaxOpening, at: &str, by: &str) -> Result<(), StorageError>;
    fn update_tax_opening(record: &TaxOpening, at: &str, by: &str) -> Result<(), StorageError>;
    fn insert_pay_snapshot(snapshot: &mut PaySnapshot) -> Result<(), StorageError>;
    fn update_snapshot_appendix(id: SnapshotId, appendix_json: &str) -> Result<(), StorageError>;
});
```

几个取数上的取舍：

- `pay_entries(conn, period_id)` 一次取整个月份，`salary_standards(conn, None, ..)`、`tax_deductions(conn, None, ..)` 一次取全表：装配一个月的输入时按员工编号在内存里分组，不做"每个人查一遍"（300 人也才几千行）。一期的 `live_departures`、`rehire_dates`、`changes`（`crates/hr-storage/src/repo/records.rs:628-643`、`:565-583`、`:497-510`）是按人查的，装配时每个在名单里的人各查一次；够不够快没有量过（第八节）。
- `pay_periods_in_tax_period` 含任何状态的月份：装配个税累计只要已封账的（服务层过滤），界面上"两个编辑中的月份落在同一期"的提示要编辑中的。
- `tax_differences_for_origins` 只取 `kind = tax_difference`、`voided = 0`、并且 `pay_period(period_id).status <> 'voided'` 的记录（挂在已作废月份里的记录不算，总纲 3.1.7）；补发、补扣、退票重发这些不经过它——它们不改任何月份的已预扣税额。
- `upsert_pay_entries` 只给重算用，调用方只传公式项的格子（手工项、被改过的 R 不传）。它是一条 UPSERT，冲突时的更新同样经过 UPDATE 触发器（1.2 节的试跑验证过），所以已封账月份连重算也写不进去。

### 2.3 事务边界

- **仓储函数不开事务。** 每个服务层用例自己决定：只读的用 `HrService::read`，写的用 `HrService::transaction`（一个用例一个事务，日志写在同一个事务里），批量导入用 `guarded_transaction`（先备份再开事务）。逐个用例的边界在第四节开头的那张表。
- 一个用例里"取出需要的数据 → 调领域规则 → 写回 → 记日志"都在同一个 `&Transaction` 上做，`Context::load(tx)`、`repo::pay::*(tx)` 都接受它；任何一步出错整个事务撤销，日志也一起撤销（不会留下"做了但没做成"的日志）。
- 三个例外要两个事务：`replay_period`、两个导出用例是"先只读地算 → 写文件 → 再开一个小事务记日志"，同一期 `export_roster` 的做法（`crates/hr-app/src/rosters.rs:204-237`）。
- `guarded_transaction` 期间持有存储层的锁，备份在开事务之前做（`crates/hr-app/src/system.rs:321-337`）；备份做不成就直接报错，不动数据。

### 2.4 封账后的写入拦截：两道，缺一不可

**第一道（服务层，给使用者看得懂的提示）**：`hr-app` 的 `pay/mod.rs` 里只有一个函数

```rust
/// 月份不是"编辑中"时报错。所有会写名单、工资表、补差记录、扣缴端税额的用例，在事务里第一件事就调它。
pub(crate) fn ensure_editable(conn: &rusqlite::Connection, period_id: PayPeriodId) -> Result<PayPeriod, AppError>;
```

- 已封账：`AppError::Message`，文字固定为"YYYY-MM 已于某日封账，更正请在之后的月份做补发或补扣"（总纲 2.3；"某日"是 `closed_at` 的日期部分）。
- 已作废：`AppError::Message`，"YYYY-MM 的工资表已作废，不能再修改"。
- 不存在：`AppError::Message`，"还没有建立 YYYY-MM 的工资表"。
- 调用它的用例清单和三个例外（`void_period`、`close_period`、`correct_pay_date`）以总纲 3.6 为准，第四节每个用例都标了。

**第二道（数据库，防程序漏洞）**：1.2 节的触发器。服务层的检查被人绕过（以后的代码、直接的 SQL）时，库会拒绝并报 `PERIOD_LOCKED_MESSAGE` 那句话。服务层把仓储的错误往上传之前统一过一遍 `repo::pay::is_locked_period`：是的话换成和第一道相同的提示（月份和封账日期从 `pay_period` 现读），否则原样转成 `AppError::Storage`。这段映射放在 `pay/mod.rs` 的一个小函数 `explain_write_error(conn, err, period_id)` 里，各用例的写入都经过它。

**不在仓储这一层做**：仓储函数不检查月份状态（"存储层不做业务校验"），靠触发器兜底。

**没有的东西**：没有任何"解除封账"的服务方法；仓储没有删除函数；`pay_period_locked_reopen` 让"改回编辑中"在库里也做不到（评审若删掉这个触发器，前两条仍然成立）。

### 2.5 字典合并的改动（`repo/dict.rs`）

总纲 3.8 要求把两个新字典加进"取值被存在哪张表的哪一列"的清单（`crates/hr-storage/src/repo/dict.rs:26-64` 的 `REFERENCES`），合并取值时改写引用。加进去是两行：

```rust
(dict::DEDUCTION_KIND, "tax_deduction", "kind", true),
(dict::PAY_OFF_REASON, "pay_member", "off_reason", false),
```

`pay_member` 没有 `voided` 列，第四个元素写 `false`（它的"还在名单里"是 `active`，不计发原因的引用数不该按 `active` 过滤——移出名单的人留着原来的原因，供"名单差异"解释）。但合并是 `UPDATE pay_member SET off_reason = ?1 WHERE off_reason = ?2`（`dict.rs:272-276`），会碰已封账月份的行，被触发器拒绝，整个合并回滚。所以 `REFERENCES` 的每一行再加一个元素"附加条件"（`&str`，空串表示没有），`reference_counts`（`:148-171`）和 `merge_dict_item_in`（`:243-289`）拼 SQL 时接在已有的条件后面：

```rust
(dict::PAY_OFF_REASON, "pay_member", "off_reason", false,
 /* 附加条件 */ " AND period_id IN (SELECT id FROM pay_period WHERE status = 'open')"),
```

其余各行的附加条件都是空串，行为不变。效果：合并「不计发原因」的两个取值时只改写编辑中月份的名单行；已封账月份的名单行留着原编码，而那个取值在字典里只是停用、没有删除（`merge_dict_item_in` 把它 `enabled = 0` 并在说明里记下并到了哪里，`dict.rs:283-287`），名称照样翻译得出来。`crates/hr-storage/tests/storage.rs:706` 的合并测试不受影响；另加一个测试盯住新行为（第七节）。表名、列名、附加条件都只能来自这个常量清单（`dict.rs:23-25` 的注释），使用者的输入一律走参数绑定。

## 三、服务层骨架：`pay/mod.rs`、`pay/view.rs`、`pay/input.rs`（WP9）

### 3.1 用例的统一写法：事务外壳加 `_in` 主体

二期工资的用例都写在 `crates/hr-app/src/pay/` 下的各个文件里，都是 `impl HrService`（同一期的做法，`crates/hr-app/src/service.rs:7-9`）。每个**写**用例拆成两层：

```rust
impl HrService {
    /// 界面调的那一层：只负责开事务、取环境、读一次时钟、调主体。
    pub fn xxx(&self, month: PayMonth, /* … */) -> Result<T, AppError> {
        self.transaction(|tx| {
            let ctx = Context::load(tx)?;
            let period = super::period_by_month(tx, month)?;
            super::ensure_editable(tx, period.id)?;        // 针对月份的写用例：第一件事
            let at = clock::now_text();                     // 时间只在外壳里读一次
            xxx_in(tx, &at, &ctx, &self.operator, &period, /* … */)
        })
    }
}

/// 主体：在调用方开好的事务里做"取数 → 领域规则 → 写回 → 记日志"。演示数据在自己的事务里直接调它。
/// 时间和操作人都由调用方传进来，主体自己不读时钟。
pub(crate) fn xxx_in(tx: &Transaction<'_>, at: &str, ctx: &Context, operator: &str, period: &PayPeriod, /* … */)
    -> Result<T, AppError>;
```

这样拆的三个理由：

- **演示数据要走和服务层一模一样的写入路径。** 补缺的入口 `sample::top_up(storage, at, by)` 只拿到 `&mut Storage`（`crates/hr-app/src/sample.rs:1076`），而 `service.rs` 归 WP4、不归 WP39；有了 `_in` 主体，`sample.rs` 在自己的事务里直接调用，演示库里"已封账的那个月"的快照就是真正的封账代码写出来的，复算才对得上。
- **预览和写入用同一段校验代码**（总纲 WP11 的要求，同一期导入 `crates/hr-app/src/import/mod.rs:192-251` 的做法）：`preview_*` 在 `self.read` 里调校验部分，`set_*` / `apply_*` 在事务里再调一遍。
- **主体不读时钟（总纲 WP39 的验收，6.2 节）。** 演示数据补缺时整个事务用同一个传进来的时间，所以写进库里的创建、修改时间、`calculated_at`、每一条日志的时间都要取调用方传给主体的 `at`，主体里不出现 `clock::now_text()`；界面上的操作由外壳读一次时钟传进去，对外的行为和以前一样。公共件 `audit_in`、`recalculate_in` 也按这个规矩收 `at`（见下表）。主体已经有很多参数时（例如 `set_included_in`），把时间和操作人合成一个结构传（`periods.rs` 的 `Actor { at, operator }`），免得撞上参数个数的 Lint。

`pay/mod.rs` 里的公共件（全部 `pub(crate)`）：

| 函数 | 做什么 |
|---|---|
| `period_by_month(conn, month) -> Result<PayPeriod, AppError>` | 按月份取；没有就报"还没有建立 YYYY-MM 的工资表" |
| `ensure_editable(conn, period_id) -> Result<PayPeriod, AppError>` | 2.4 节的第一道拦截，顺带把月份记录交给调用方 |
| `audit_in(conn, at, operator, action, entity_type, entity_id, summary) -> Result<(), AppError>` | 记一条操作日志，时间取传进来的 `at`。它和 `HrService::audit`（`crates/hr-app/src/service.rs:510-534`）做同一件事，只是拿 `&str` 当时间、操作人、`changed_fields` 固定为空——因为 `service.rs` 不是 WP9 的文件，不改它 |
| `explain_write_error(conn, err, period_id) -> AppError` | 仓储错误往上传之前过一遍：`is_locked_period` 为真换成第一道的那句提示，唯一约束错误按用例转成看得懂的话，其余原样包成 `AppError::Storage` |
| `label_of(employee_no, name) -> String` | 日志里的"某（工号）" |
| `recalculate_in(tx, at, ctx, period, operator) -> Result<CalcSummary, AppError>` | 3.5 节：装配 → 计算 → 写公式格 → 记计算时间（取传进来的 `at`）。所有会改动金额的用例在同一个事务里调它 |
| `assemble(conn, ctx, period) -> Result<Assembled, AppError>` | 3.3 节的输入装配，在 `input.rs` |

操作日志里"对象编号"（`audit_log.entity_id`）的写法，四种对象各有定法：月份有关的日志用月份文字 `2027-01`（`pay_period` 的编号是内部编号，月份才是人认得的）；名单、工资表的日志用 `"2027-01:<员工编号>"`；薪酬标准、扣除记录、补差记录用记录编号；工资项目、规则用编码（`fixed_wage`、`pay.fixed_ratio`）。摘要里**一律不写金额**（总纲 1.5 第 6 条；同一期 `crates/hr-app/src/service.rs:510` 的约定），人数、格数、项目名称、原因、日期可以写。

### 3.2 名单和装配共用的小函数：一个人在某一天的状态

取名单（4.1）、算在职起止日（3.3）、算月末部门都要回答"某年某月某人是什么状态、在不在职"。一期只存**现在**的状态，历史靠三样东西：变动履历（生效日期、变动前后的状态，`crates/hr-storage/src/repo/records.rs:497-510`）、离职记录（每段一条，`:628-643`）、内退记录（`:741-763`）。`pay/mod.rs` 里放两个私有小函数，都只读：

```rust
/// 一个人在某一天在不在职：一期的 employment::employed_on（离开当天不算在职，crates/hr-domain/src/employment.rs:15-30）。
/// 最初入职用 first_entry_date，没有时用 company_entry_date（同一期人数快照，crates/hr-app/src/system.rs:381-386）。
fn in_service_on(conn: &Connection, employee: &Employee, day: Date) -> Result<bool, AppError>;

/// 一个人在某一天的「在岗状态」编码：把没撤销的变动履历按生效日期重放，取那一天之前（含）最后一条变动之后的状态。
/// 第一条变动之前的状态：变动类型是"入职"的当作未正式入职，否则用它的变动前状态（编号快照，没有快照用名称反查编码）；
/// 没有任何履历的人，入职之后一直是档案上现在的状态。认不出来的当作档案上现在的状态。
fn status_on(conn: &Connection, ctx: &Context, employee: &Employee, day: Date) -> Result<String, AppError>;
```

`status_on` 的输入每人都查三遍（履历、离职、内退）太浪费，实际写成一个 `Timeline` 结构：一次读出某人的履历、各段离职、各段内退，再回答 `in_service(day)` 和 `status(day)`。它是一期数据的时间线在服务层的读法，不含业务公式；"哪一天算在职"仍是一期的 `employed_on`。

### 3.3 输入装配：`assemble` 的取数步骤

把算一个工资月份要用的全部输入从库里取齐，装成总纲 3.3 的 `PeriodInput`。**只读**；封账时每人一行的快照也从它的结果拆出来，所以这里取错，页面上算错、快照复算也错。

```rust
// pay/input.rs（WP9）
pub(crate) struct Assembled {
    /// 交给 hr_domain::payroll_run::calculate 的输入。
    pub input: PeriodInput,
    /// 名单行和 input.employees 里那一行的对应：第 n 项是名单行的编号。
    pub member_ids: Vec<PayMemberId>,
    /// 不进输入的人（档案已作废、当月一天都不在职、名单口径和薪酬标准的发法不一致），页面上当"算不出来"显示。
    pub skipped: Vec<PayProblemView>,
}

/// 装配一个工资月份的输入。
pub(crate) fn assemble(conn: &Connection, ctx: &Context, period: &PayPeriod) -> Result<Assembled, AppError>;

/// 某个月生效的那一段薪酬标准（不看发法）；没有返回 None；两段重叠是数据问题，报错让人去薪酬标准页检查。
fn effective_segment(segments: &[SalaryStandard], month: PayMonth) -> Result<Option<&SalaryStandard>, AppError>;
```

**整月取一次的**（按员工编号或名单行编号在内存里分组，不做"每个人查一遍"）：

1. `items`：`repo::pay::pay_items` 的全部，**含停用的**，按 `sort_order`——输入和快照里的项目清单都以它为准（`domain.md` 3.2"含停用的项目"），停用的项目不进计算（`calculate` 只认启用的，`domain.md` 2.10 的整月检查和第 4 步）。页面上的列另说：编辑中的月份只画启用的项目，已封账月份里后来停用的项目照库里存的格显示（`PayrollView` 以总纲 3.6 为准）。
2. `rules`：`repo::pay::pay_rules` 里没作废的；对 `pay_rule::RULES` 里除 `pay.pay_day`、`pay.pay_month_lag` 之外的每个键，按它的 `scope` 换算月份（工资规则用 `period.month`，个税参数用 `period.tax_period`），用 `pay_rule::effective` 取"不晚于"的最新一版，取到的才放进 `input.rules`。缺的键**不在这里报错**，留给 `calculate` 里的 `resolve` 报"还没有设置「××」，请到工资规则里填入并核对"（总纲 2.4）。`rule_versions_json` 从同一份清单生成（3.5 节）。
3. `members`：`repo::pay::pay_members(period.id)` 里 `active = 1` 的，按编号（页面上的显示顺序由 `payroll()` 另排）。
4. `entries`：`repo::pay::pay_entries(period.id)`；`standards`：`salary_standards(None, false)`；`deductions`：`tax_deductions(None, false)`；`adjustments`：`pay_adjustments(Some(period.id), None, false)`。
5. 个税累计要用的月份（3.4 节）：`repo::pay::pay_periods()` 里**已封账**、税款所属期和本期同一年度、排在本期之前的月份，连同它们各自的 `pay_members`、`pay_snapshots`、挂在它们上面的税款差额（`tax_differences_for_origins`），以及 `tax_openings(本纳税年度)`。

**每个在名单里的人**（依次得到 `EmployeePayInput` 的一项）：

1. 档案：`crate::employees::live_employee`（`crates/hr-app/src/employees.rs:739-744`）。已作废的**不进输入**，放进 `skipped`，提示"档案已作废，请重新取名单"。
2. 冻结的文字：`employee_no`、`name` 取档案现值（封账后档案再改，快照里还是当时的），`department_name` 按 `pay_member.department_id` 用 `ctx.names.department_name` 翻译。
3. `pay_method`、`included`、`member_id` 取名单行。
4. 薪酬标准：`effective_segment(这个人的各段, period.month)` → `StandardRef { id, effective_from, amount_cents }`；没有就是 `None`，由 `calculate` 报"没有现行有效的薪酬标准"。取到的那一段的发法和名单行上的 `pay_method` 不一致时**不进输入**，放进 `skipped`，提示"名单口径（年薪制）和现行薪酬标准的发法（固定月金额）不一致，请点「重新取名单」"。
5. 在职起止 `employed`：用 `Timeline` 从月初到月末逐天问 `in_service`。第一天在职的日子是 `from`、最后一天是 `to`；两头正好是整月 → `None`（整月不折算）；一天都没有 → **不进输入**，放进 `skipped`，提示"某（工号）在 YYYY-MM 没有一天处于在职状态（入职之前或已经离职），不计算；确实要发请检查档案里的日期或重新取名单"。同一个月里离开又复职（两段在职）的，第 1 步不支持，按第一段算并在 `PayrollView.warnings` 里记一条提醒（第八节）。
6. `manual`：这个人格子里 `origin = manual`、项目来源是手工、种类不是文字的，`(项目编码, amount_cents)`；`texts`：文字项的 `(项目编码, text_value)`。
7. `overrides`：`origin = override` 的格，`(项目编码, amount_cents)`——就是被改成扣缴端数的 R（0.2 第 1 条）。
8. `adjustments`：本月挂在他名下、没作废的一次性发放、补发补扣和税款差额 → `AdjustmentInput { id, kind, amount_cents, tax_method, category, in_gross, in_union_base }`（总纲 3.3；`category` 是 `Option<NoTaxCategory>`，`kind`、`category`、`in_union_base` 是修订版加的）。
9. `tax`：3.4 节。**不计发的人**（`included = false`）的 `tax` 一律装配成零——`history` 全零、`sibling = None`、`already_withheld_cents = 0`、`claims_month = true`、`extra_deduction_cents = 0`，只有 `agent_tax_cents` 照名单行：`calculate` 第 1 步就跳过他，这些数不参与计算；写成零是为了他那一行快照里不留下"好像认领过扣除"的数（3.4 节第 6 步只减计发的那些笔，两处一起保险）。

**装配时故意不做的事**：不补默认值（缺薪酬标准就是 `None`，缺参数就让 `resolve` 报错），不改任何库里的数，不读时钟。

### 3.4 个税的累计数怎样装配（`EmployeeTaxContext`）

先约定几个词。**本期**是这个工资月份的税款所属期 `period.tax_period`，**本纳税年度**是它的 `tax_year()`。**之前的月份**是已封账、税款所属期在本纳税年度、并且排在本期之前的工资月份 Q——`Q.tax_period < 本期`，或者 `Q.tax_period == 本期` 且 `Q.month < period.month`；按 `(税款所属期, 工资月份)` 从小到大。其中 `Q.tax_period == 本期` 的叫**同期的前一笔**。没封账的月份不算"之前的月份"，所以封账的先后顺序要有保证：同一期先封前一笔、税款所属期在前的先封，都由 `close_check` 拦（4.8 节第 8、9 条；补充口径 D）。月份的种类在这里最容易弄错：比较的是税款所属期，同期之内再比工资月份。

**E 在 Q 的名单里**指 Q 的 `pay_member` 里有 E 且 `active = 1`，**不论计不计发**；"E 在 Q 里计发"还要 `included = 1`。**应扣月合计(E, q)** 是 E 的没作废的扣除记录里 `start_month <= q` 且（没有截止或 `q <= end_month`）的每月金额之和——按扣除记录**现在**的起止月份算，q 是一个税款所属期。**挂在 Q 上的税款差额**是 `kind = tax_difference`、`origin_period_id = Q`、没作废、而且它自己所在的月份没作废的那些记录（仓储函数 `tax_differences_for_origins`，2.2 节；补充口径 C）。

对名单里的每个人 E（**不计发的人不走下面这几步，`tax` 一律装配成零**，3.3 节第 9 步）：

1. **期初累计数** `tax_opening(E, 本纳税年度)`。只在它的 `as_of_month` 和本期同一年度、并且 `as_of_month < 本期` 时采用：五项从它的五个数起算，`floor = as_of_month`。`as_of_month >= 本期` 是填错了（期初数是"截至上一期"的），E 不进输入，提示"期初累计数的截至月份（YYYY-MM）不早于本期，请到个税资料里检查"。没有期初数（本年度第一期启用）时四项从 0 起算，`floor` 取本年度第一期之前的那一期。
2. **任职受雇月份数**。从期初累计数的 `months_employed` 起算，遍历之前的月份里税款所属期晚于 `floor` 的每一个 Q：E 在 Q 的名单里、并且 Q 的税款所属期和前面已经数过的都不相同 → `history.months_employed` 加 1。**一个税款所属期只算一个月**：同一期发两份、两份都封账，也只加 1（`domain.md` 3.1 第 4 条）；E 不计发的月份也算（补充口径 A，见下面）。
3. **收入、专项扣除、已预扣税额和手工的其他扣除**。遍历之前的月份里税款所属期晚于 `floor`、E 在 Q 里计发的每一个 Q，从快照取回这一笔的数（下面"怎样从快照取回一笔的数"）：
   - Q 的税款所属期**早于**本期：`history` 的收入、专项扣除各加上这一笔的数，已预扣税额加上这一笔的"存下的 R − 挂在 Q 上的税款差额之和"，其他扣除加上这一笔里手工的部分；
   - Q 是**同期的前一笔**：收入、专项扣除累加进 `sibling` 的前两项，`sibling` 的第三项（其他扣除）= 这一笔**实际认领的扣除额**（快照输入里的 `tax.extra_deduction_cents`）+ 这一笔里手工的其他扣除，`already_withheld_cents` 累加"存下的 R − 挂在 Q 上的税款差额之和"（总纲 3.1.7：同期的前几笔照样更正）；**不**往 `history` 的这几个累计数里加（`history` 严格是"本期之前"的数，`domain.md` 3.1 第 5 条），只算了上面那一个月。
4. **其他扣除里来自扣除记录的部分：按"应扣"算，不取已封账月份当时记的数。** 对税款所属期 q 满足 `floor < q < 本期`、并且 E 在 q 的某个已封账月份的名单里的每一个 q，`history` 的其他扣除加上 应扣月合计(E, q)；一个税款所属期只算一次，E 不计发的月份也算（和第 2 步同一个条件：减除费用算了一个月，扣除也要算一个月）。理由：扣除记录的起始月可以填进已封账的税款所属期（二期方案 5.6、总纲 1.5 第 3 条"不锁输入的日期段"），已封账月份的数不能改，少扣的只能靠累计数在编辑中的月份补回来；取"当时记的数"，3～5 月少扣的就永远补不回来（`delivery.md` 第七章问题 11）。`q <= floor` 的部分不按记录重算：期初累计数是以扣缴端的数为准的，含了截至那一期的一切（第八节 C18）。
5. `sibling` 是 `Some(三项合计)`当且仅当同期的前一笔里 E 在名单里；其中 E 不计发的那些笔三项都是 0，也不贡献 `already_withheld_cents`。`claims_month = sibling.is_none()`——**同期的前一笔里 E 在名单里，不论计不计发，本期就不再认领**：减除费用一期只计一次，前一笔即使没计发，这个月也已经在第 2 步数过了。E 不计发时 `sibling` 仍记成 `Some`（三项全 0），是为了让 `calculate` 的防呆检查（"`claims_month = false` 而 `sibling` 是 `None`"报问题，`domain.md` 2.10 第 7 步第 5 条）在这种情况下不误报。
6. `extra_deduction_cents`（本笔认领的、来自扣除记录的扣除额）：本期认领月份时（`claims_month = true`）就是 应扣月合计(E, 本期)；不认领时是 `max(0, 应扣月合计(E, 本期) − X)`，其中 X = 同期前几笔里 E **计发**的那些笔快照输入里的 `tax.extra_deduction_cents` 之和——前几笔已经认领的不重复认领（扣除额一期只认领一次，`domain.md` 2.9），前几笔封账之后才登记、起始月落在本期的扣除记录由本笔补上（第八节 C18）。**不计发的笔不计入 X**：它没有真的认领，按 0 计（它的快照输入里这一项本来就是 0，3.3 节第 9 步；两处一起保险）。这样这一期各笔认领的扣除额合计恰好是 应扣月合计(E, 本期)：前一笔计发 5,000.00、应扣没变时，后一笔是 0，`sibling` 里带着那 5,000.00；前一笔不计发时，后一笔是 5,000.00，`sibling` 里是 0。
7. `agent_tax_cents`：名单行上的。

**怎样从快照取回一笔的数。** Q 已封账，它那一笔以快照为准：`snapshot::decode(document_json)` 得到 `SnapshotDoc`（`input.employees[0]` 是 E 这一笔的输入——项目清单和属性、补差、他当时的 `tax`），`snapshot::decode_result(result_json)`（`domain.md` 1.3）得到封账那一刻的 `PayLineResult`（下面叫 `line`）。五项这样来，前三项**一律调 `payroll_run::tax_amounts`**（总纲 3.3；修订版采纳了领域分册 1.3 的签名）——它就是 `calculate` 第 7 步算"本笔三项"用的那一个函数，同一个定义只写那一处，服务层不自己"按属性求和"：

- 收入、专项扣除、手工的其他扣除：`payroll_run::tax_amounts(&doc.input.items, &这个人的 adjustments, &line.amounts)?`，返回的 `TaxPeriodAmounts` 的 `income_cents`、`special_deduction_cents`、`extra_deduction_cents` 依次是这三项。它只看启用的手工项，`amounts` 里没有的编码按 0，整数分相加、溢出报错；第三项**只有手工的"其他扣除"**（企业年金、商业健康险这类按月填的手工项），不含认领的扣除额。收入的定义（J ＋ 不计入应发但计税的手工发放项 ＋ 不计入应发的"并入当月"调整净额）、专项扣除的定义（带"税前扣除的三险一金"属性的项目之和，"其他单位代缴"两项是"与计税无关"，不进来——默认口径问题 6）以 `domain.md` 2.10 第 7 步为准，这里只是说明，不改它。
- 实际认领的扣除额 = 这一笔输入里的 `tax.extra_deduction_cents`（`doc.input.employees[0].tax.extra_deduction_cents`；**只进 `sibling`**：同期合并时它就是前几笔认领的数）。
- 已预扣税额 = `line.amounts["income_tax"]`（生效的 R，可能是改成扣缴端的数）− 挂在 Q 上的、E 的税款差额的金额之和（`tax_differences_for_origins`，2.2 节）。税款差额正数是退还多扣的税款、负数是补收少扣的（补充口径 C），减掉之后原月份的"已预扣税额"就是扣缴端最终扣的数。退还的金额在**保存时**就受 4.6 节的上限拦着——不能超过"存下的 R − 已登记的税款差额"（总纲 8.7、补充口径 C），所以这里减出来不会小于 0；领域层 `tax_for_period` 对负数的检查（`domain.md` 2.9 第 1 步）只是第二道防线。

"不从快照取"**只针对**本期之前各期进 `history` 的、来自扣除记录的那一部分（第 4 步按记录重算）；同期的前一笔进 `sibling` 的那一部分取它快照里实际认领的数（第 3 步），第 6 步要用的"前几笔当时认领了多少"也是它。

**服务层和领域层约定死的几件事**（和 `domain.md` 2.9、3.1 对照过，两边一致；总纲 8.2 采纳了本分册第一轮的四步）：`history` 严格是"本期之前"的累计数，**不含**同期的前一笔；前一笔的三项通过 `sibling` 并进本期合计，它的税额通过 `already_withheld_cents` 减掉；**它那一个月由服务层算进 `history.months_employed`**（`domain.md` 3.1 第 5 条"本期已经认领的月份"），领域层只照"`claims_month = false` 就不再加一个月"做（总纲 WP5 的验收）。两处只能有一处加，否则减除费用算两次。领域分册 3.1 第 4 条"其他扣除"那一句、2.9 的表里"前几笔少认领的由本笔补上"那半句、3.1 第 5 条"不计发的那些笔 `sibling` 也记 `Some`"那一句都已经改过来了（`domain.md` 2.9、3.1；它的行号这一轮还在变，以内容为准），和本节第 4～6 步一致。

**例子一：封账演练 ⑥ 的数**（`delivery.md` 5.3）。已封账月份的税款所属期是 2027-01，编辑中月份的是 2027-02；某在封账之后登记了一条每月 2,000.00 的子女教育，起始月 2027-01。装配 2027-02 时：第 4 步里 q = 2027-01 的应扣月合计多 2,000.00（已封账那一笔当时没扣），第 6 步本期的扣除额也多 2,000.00；累计应纳税所得额少 4,000.00，某这一档的税率是 10%，R 少 400.00（926.90 → 526.90）。已封账月份的快照和格都没动，复算仍一致。其他扣除若取快照里当时记的数，只有本期这 2,000.00 起作用，R 只少 200.00。

**例子二：税款差额**（补充口径 C）。某在上月存下的 R 是 200.00，扣缴端最终扣的是 188.00；本月给他登记一笔税款差额 +12.00（名目"退还多扣的税款"，关联上月），他的实发多 12.00，应发和本月的 R 都不变。之后装配本月的累计时，上月那一期的已预扣税额按 188.00 计，累计跟着扣缴端走；作废那笔记录（本月还在编辑中）就回到 200.00。上月本身已封账，它的快照、存的格、复算都不受影响。

**跨年。** 本纳税年度的第一期没有"之前的月份"，期初数要么没有、要么不在本年度，四项从 0 起算，累计自动重新起算。12 月工资表次年 1 月发放的例子：本期是 1 月、属下一年度，上一年 12 月那个税款所属期的月份年度不同，不进来。

**复职的人沿用累计**（默认口径问题 15）。复职沿用原工号（`crates/hr-app/src/status.rs:295-304`），员工编号不变，期初累计数和以前的月份都按员工编号找得到，累计自然接着算；离开的那几个月不在名单里，不计入任职受雇月份数。答复"复职后累计重新起算"时只改第 2～4 步（只取最近一次复职生效日期之后的月份，并把期初数忽略），表和别处不动。

**任职受雇月份数的默认数法（补充口径 A，请财务确认）。** 从期初累计数的 `months_employed` 起算，之后本年度里每一个"E 在名单里"的已封账**税款所属期**加 1，**不计发的月份也算**——不计发不改档案状态，人还是本单位职工。系统里没有建工资月份的月份不算。答复"不计发不算"时改第 2 步的一个条件（第 4 步跟着同一个条件）。

### 3.5 自动重算、参数版本和"结果是不是最新的"

总纲 1.5 第 4 条：改了手工项就自动重算整月，"计算"按钮留给"薪酬标准、扣除记录、参数改了之后手动刷新"。落地成一个公共函数：

```rust
// pay/mod.rs
pub(crate) struct CalcSummary {
    pub employees: usize,          // 进了输入的人数
    pub included: usize,           // 其中计发的
    pub problems: Vec<PayProblemView>,
    pub warnings: Vec<PayWarningView>,
}

/// 装配 → 计算 → 写公式格 → 记计算时间。在调用方的事务里。
pub(crate) fn recalculate_in(tx: &Transaction<'_>, ctx: &Context, period: &PayPeriod, operator: &str)
    -> Result<CalcSummary, AppError>;
```

步骤：

1. `assemble`。
2. `payroll_run::calculate(&input)`。返回 `Err` 是全月性的错（缺参数），见下面"算不出来怎么办"；逐人的错在 `output.problems` 里，不影响别人。
3. 把 `input` 复制一份、清空每个人的 `overrides`，再 `calculate` 一遍，只取这一遍里**被改过的计算格**的数当"系统数"写进 `system_cents`（0.2 第 1 条）。这样扣缴端数改过 R 之后，再改考勤扣款之类的输入，税额核对面板上的"系统数"仍是当前的系统数。两遍都是纯函数；几百人的量级"未验证"（第八节）。
4. 写公式格。对每个进了输入的人、每个来源是 `formula` 或 `standard` 的启用项目（0.2 第 8 条）：计发的人取 `line.amounts[编码]`，`amount_cents = system_cents = 它`，`origin = calculated`；不计发的人或这一项没有数的写 NULL（不留上一次的旧数）；文字清空。库里是 `override` 的格不走这份清单：金额和来源保留，只把它自己的 `system_cents` 换成第 3 步取到的系统数（`update_pay_entry`）。手工项、文字项不动。公式格一次 `repo::pay::upsert_pay_entries`。
5. 写月份：`calculated_at`、`calculated_by`、`rule_versions_json`（格式见下）。
6. 返回 `CalcSummary`。`problems` 是 `output.problems`（每条前面加"某（工号）："）加上 `assembled.skipped`；`warnings` 是实发小于 0 的行（0.2 第 4 条）加上 3.3 第 5 步的两段在职提醒。

**哪些用例调它**（都在同一个事务里）：显式的 `calculate_payroll`；会改动金额的 `set_entries`、`clear_override`、`set_included`、`add_member`、`remove_member`、`refresh_members`、`save_adjustment`、`save_adjustments`（只重算一次）、`void_adjustment`、`apply_agent_tax`；`close_period` 封账前最后写一遍。不调的：`set_negative_note`、`set_agent_tax`（不改金额）、`void_period`。没算过的月份被这些用例改了也一样重算——"保存后自动重算"对没算过的月份同样成立，"没算过时公式格为空"只在还没人改过的时候成立。

**算不出来怎么办。** 逐人的错照常写别人的格。全月性的错（还没设置某个参数）时**不写公式格、不记计算时间，但手工项照常保存**，页面随后显示"结果不是最新的"，点"计算"时才报"还没有设置××"。这样使用者在规则填好之前也能先录手工项，不会被一个缺参数拦住。显式的 `calculate_payroll` 遇到全月性的错照常报错、什么都不写。

`rule_versions_json` 是 3.3 节第 2 步取到的那份参数版本，封账时定稿（之后月份记录不再改它）：

```rust
// pay/view.rs
#[derive(Serialize, Deserialize)]
pub struct RuleVersion { pub effective_from: String /* YYYY-MM */, pub value_text: String }
pub type RuleVersions = BTreeMap<String /* 键 */, RuleVersion>;
// {"pay.fixed_ratio":{"effective_from":"2026-01","value_text":"0.40"},"tax.basic_deduction":{"effective_from":"2026-01","value_text":"5000.00"}}
```

**"结果是不是最新的"（`PayrollView.needs_recalc`）**在 `payroll()` 里现算：装配一遍、`calculate` 一遍，和库里存的公式格逐项比（不含 `override` 的格；计发的人比金额，不计发的人公式格应当为空），有任何一处不同、或者 `calculated_at` 为空，就是 `true`。它不写库。每次打开页面都要装配和计算一遍，几百人的量级"未验证"（第八节）。

### 3.6 展示结构：都以总纲 3.6 为准，本分册只定写工作簿用的两种行

原则同总纲 1.5 第 10 条、3.6：界面上要显示的文字（姓名、原因名称、项目名称、日期）在服务层翻译好；`PayProblemView::message` 是能直接显示的一句（领域层的 `DomainError` 文字本身就是给使用者看的，`crates/hr-domain/src/error.rs:5-16`）。

第一轮本分册草拟的展示结构——`PayProblemView`、`WarningKind`、`PayWarningView`、`CalcReport`、`MemberLabel`、`MemberRefresh`、`DiffRow`、`MemberDiff`、`PayRuleView`、`CloseReport`、`PayDateCorrection`、`SimpleImportPreview`、`SimpleImportResult`、`AgentTaxRow`、`AgentTaxImportPreview`、`PayrollExport`、`EntrySource`——总纲修订版全部采纳进了 3.6，**以总纲为准**，这里不再抄一遍。几处填写时的说明（字段的含义总纲没有细写的）：

- `MemberRefresh.removed`：重新取名单后不再符合条件、置成 `active = 0` 的；手工加入的人不会被它移出，只有 `remove_member` 能（4.1 节）。
- `PayRuleView.current`：按"今天"所在的月份取的那一版；`reference`：`pay_rule::default_value`（发薪日两个键没有参考值，为空）。
- `AgentTaxImportPreview.unmatched`：工号不在名单里、或这个人本月不计发——提醒并跳过，不算错误；只有 `bad_amounts` 让 `has_errors` 为真（4.9 节）。
- `CloseReport.member_count`、`included_count`：名单人数（含不计发的）和计发的人数，两个口径分开写（`delivery.md` 5.3 的 ④）；`CloseCheck.this_month`、`previous` 的 `MonthTotals` 同样。
- 第 2 轮修订加的三个字段怎么填（总纲 3.6）：`MonthTotals.status` 是那个月份现在的状态——上个月还在编辑中时 `previous.status` 是编辑中，界面据此写"上个月还没封账，数字还会变"；`CloseCheck.must_close_first` 是第 8、9 条成立的月份，工资月份从小到大、去重；`PayLineView.joined_by` 取名单行的 `joined_by`（`JoinSource`，4.2 节）。都在 4.2、4.8 节。
- `PayDateCorrection.note`：归期变了时写明影响的那一句（4.8 节）。

总纲留给本分册定的只有写工作簿的两个公开函数要用的行类型（总纲 3.6："行的类型由服务分册定，数据由调用方给"）。金额用整数"分"，写文件时才换成元（4.9 节）：

```rust
// pay/standards_import.rs：write_standards_workbook 的一行（工号、姓名、发法、金额、生效月份、备注）
pub struct StandardsImportRow {
    pub employee_no: String, pub name: String, pub method: PayMethod, pub amount_cents: i64,
    pub effective_from: YearMonth, pub note: String,
}
// pay/tax_import.rs：write_agent_tax_workbook 的一行（工号、姓名、本期税额）
pub struct AgentTaxImportRow { pub employee_no: String, pub name: String, pub agent_cents: i64 }
```

## 四、服务层用例（WP10～WP19、WP37、WP38、WP40）

### 4.0 一张表先看全：事务、拦截、重算、日志

签名以总纲 3.6 为准，下面每个用例不再重复签名以外的契约内容。"拦截"指事务里第一件事调 `ensure_editable`；"重算"指同一个事务里调 `recalculate_in`（3.5 节）。

| 用例 | 取数 / 事务 | 拦截 | 重算 | 操作类型 / 对象 | 要界面二次确认 |
|---|---|---|---|---|---|
| `pay_periods`、`next_period_defaults` | 只读 | — | — | — | — |
| `create_period` | 一个事务 | 不调（新建） | 不调 | `register` / `pay_period` | 新建月份的对话框里显示名单预览（可选） |
| `void_period` | 一个事务 | 不调（只对编辑中的月份） | 不调 | `void` / `pay_period` | **要**：填原因；列出人数、手工项数，写明不能恢复、不能重建同一个月 |
| `refresh_members` | 一个事务 | 调 | 调 | `modify` / `pay_period` | 不用（结果在返回值里） |
| `set_included` | 一个事务 | 调 | 调 | `modify` / `pay_member` | 关掉时选原因（必填）；恢复不用 |
| `add_member` | 一个事务 | 调 | 调 | `register` / `pay_member` | 不用 |
| `remove_member` | 一个事务 | 调 | 调 | `void` / `pay_member` | **要**：填原因（手工加入的人才行） |
| `member_diff` | 只读 | — | — | — | — |
| `set_negative_note` | 一个事务 | 调 | 不调 | `modify` / `pay_member` | 不用 |
| `payroll` | 只读 | — | — | — | — |
| `calculate_payroll` | 一个事务 | 调 | 就是它 | `calculate` / `pay_period` | 不用 |
| `preview_entries` | 只读 | 读到已封账就报错 | — | — | 粘贴、导入先看预览再确认 |
| `set_entries` | 一个事务 | 调 | 调 | `modify` / `pay_entry` | 不用（预览已确认） |
| `clear_override` | 一个事务 | 调 | 调 | `modify` / `pay_entry` | 建议：说明会按系统数重算实发 |
| `salary_standards`、`current_salary_standard` | 只读 | — | — | — | — |
| `save_salary_standard` | 一个事务 | 不调（不针对月份） | 不调 | `register` 或 `modify` / `salary_standard` | 新的一段会截止旧的一段时，确认里写明"旧的一段自动截止到 ×× 月" |
| `void_salary_standard` | 一个事务 | 不调 | 不调 | `void` / `salary_standard` | **要**：填原因 |
| `tax_deductions`、`tax_openings`、`tax_opening_drafts` | 只读 | — | — | — | — |
| `save_tax_deduction` | 一个事务 | 不调 | 不调 | `register` 或 `modify` / `tax_deduction` | 不用；追溯提示照常显示 |
| `void_tax_deduction` | 一个事务 | 不调 | 不调 | `void` / `tax_deduction` | **要**：填原因 |
| `save_tax_openings` | 一个事务 | 不调 | 不调 | `modify` / `tax_opening` | 保存前列出人数（向导的核对步）；保存后的提醒不拦 |
| `pay_rules`、`pay_items` | 只读 | — | — | — | — |
| `save_pay_rule` | 一个事务 | 不调 | 不调 | `parameter` / `pay_rule` | 不用 |
| `void_pay_rule` | 一个事务 | 不调 | 不调 | `void` / `pay_rule` | **要**：填原因 |
| `save_pay_item` | 一个事务 | 不调 | 不调 | `dict_maintain` / `pay_item` | 不用 |
| `adjustments` | 只读 | — | — | — | — |
| `save_adjustment` | 一个事务 | 调 | 调 | `adjust` / `pay_adjustment` | 不用（原因是必填项） |
| `save_adjustments` | 一个事务 | 调 | 调（一次） | `adjust` / `pay_adjustment` | 不用（原因是必填项；选了哪些人界面自己知道）；有任何一人不过就整批不写 |
| `void_adjustment` | 一个事务 | 调 | 调 | `void` / `pay_adjustment` | **要**：填原因 |
| `tax_check` | 只读 | — | — | — | — |
| `set_agent_tax` | 一个事务 | 调 | 不调 | `tax_check` / `pay_period` | 录入面板里确认（可选） |
| `apply_agent_tax` | 一个事务 | 调 | 调 | `tax_check` / `pay_entry` | **要**：列出几个人、说明改的是实发所依据的税额 |
| `close_check` | 只读 | — | — | — | 封账确认框的内容（本月、上个月的合计和变化也在这里） |
| `close_period` | 一个事务 | 不调（只对编辑中的月份） | 调（最后写一遍） | `close_period` / `pay_period` | **要**：红色确认框，列名单人数、计发人数和上个月并排的合计，写明封账后不能修改 |
| `correct_pay_date` | 一个事务 | 不调（只对已封账的月份） | 不调 | `modify` / `pay_period` | **要**：税款所属期会变时写明影响 |
| `replay_period` | 只读，之后一个小事务记日志 | — | — | `replay` / `pay_snapshot` | 不用 |
| 三个 `preview_*_import` | 只读 | `preview_agent_tax_import`、`preview_sheet_import` 读到已封账就报错 | — | — | 预览之后确认 |
| 三个 `apply_*_import` | `guarded_transaction`（先备份） | 只有 `apply_agent_tax_import` 调（另两个不针对月份） | 都不调 | `import` / 对应的表；导入扣缴端税额那个照 `set_agent_tax` 记 `tax_check` / `pay_period` | **要**：写明先自动备份 |
| `export_file_names` | 只读 | — | — | — | — |
| `export_payroll`、`export_pay_slips` | 只读 + 一个小事务记日志 | — | — | `export` / `pay_period` | 导出身份证号完整值时**要** |
| `write_standards_workbook`、`write_agent_tax_workbook` | 自由函数，不碰库 | — | — | — | —（只给测试当夹具） |

校验顺序的总规矩（同一期各用例的做法，如 `crates/hr-app/src/status.rs:199-280`）：先查"东西在不在"（月份、员工、名单行、记录），再查字典编码（`check_dict`，`crates/hr-app/src/service.rs:557-580`），再调领域层的规则，最后在写入时把数据库拒绝的原因翻译出来（`explain_write_error`）。只有提醒没有错误的照常保存（"只有提醒没有错误的照常保存"，`status.rs:277`）。作废类的用例原因必填（"作废要填写原因，原因会记进操作日志"，`crates/hr-app/src/records.rs:90-93`）。

### 4.1 工资月份与名单（`pay/periods.rs`，WP10）

#### `pay_periods()`

只读。全部月份（含已作废的）新的在前；`member_count` 是 `active = 1` 的行数；作废的三栏（`void_reason`、`voided_at`、`voided_by`）照月份记录带出（总纲 3.6 的 `PayPeriodView`）。

#### `next_period_defaults() -> PeriodDefaults`

只读（总纲 3.6；修订版加）。给"新建月份"对话框的预填值，不写库、不记日志：

1. **下一个月份**：`last_pay_period`（含已作废的）有 → 它的月份用 `PayMonth::next()` 加一个月（总纲 3.2）；库里一个月份都没有 → `PayMonth::of(ctx.today)`（技术上的默认值，使用者可以改）。
2. **计划发放日期**：`pay_rule::resolve_payday(&rules, 月份)` 得到 `Option<PaydayRule>`，再 `pay_rule::default_pay_date(rule, 月份)`（总纲 3.3；`resolve_payday` 两条都没有时返回 `None`、只设了一条时报错，`domain.md` 2.5）。`None` 时预填的日期为空，界面上让使用者直接填日期；报错时本用例照常报错（`next_period_defaults` 返回 `Err`，对话框打不开——提示里写明去工资规则里补哪一项）。
3. **税款所属期**：计划发放日期有值时是 `Some(TaxPeriod::of(计划发放日期))`，否则 `None`。
4. 返回 `PeriodDefaults { month, pay_date, tax_period }`。

#### `create_period(month, pay_date, tax_period)`

- 事务：一个（建月份、写名单、记日志）。不调 `ensure_editable`。对话框里的预填值来自 `next_period_defaults`，三个值使用者都可以改。
- 校验顺序：
  1. 同一个月份只能建一次：`pay_period_by_month` 查得到（**任何状态，含已作废**）→ "YYYY-MM 的工资表已经建过，不能重复建"。
  2. 只能建在最后一个月份之后：`last_pay_period` 的月份不早于本月 → "新建的月份要在 ×× 月之后，过去的月份不补建"。
  3. 税款所属期：`tax_period` 为空按 `TaxPeriod::of(pay_date)` 带出；给了就用给的，允许和发放日期所在的月不同（总纲 3.1.4"可以改"）。计划发放日期不早于本月 1 日（早于就报"计划发放日期不能在这个月之前"）。
- 步骤：按第五节 5.1 的规则取名单 → `insert_pay_period`（`status = open`、`planned_pay_date`、`tax_period`，其余默认）→ 逐人 `insert_pay_member`：`pay_method` 取这个人本月生效的那一段薪酬标准的发法、没有按状态的默认口径（5.1 节），`included = 1`、`off_reason = ''`、`joined_by = rule`、`active = 1`、`department_id` 取月末部门。不自动计算。
- 日志：`register` / `pay_period` / 编号 `2027-01`："新建 2027-01 工资表：计划 2027-01-10 发放，税款所属期 2027-01，名单 N 人"。
- 信号：返回 `PayPeriod`；名单里没有薪酬标准的人这一步不报错，到计算时才进"算不出来"。

#### `void_period(month, reason)`

- 事务：一个。不调 `ensure_editable`（它只对编辑中的月份）；自己查状态：不是 `open` → "已封账的月份不能作废" / "这个月份已经作废"。
- 校验顺序：原因非空 → 状态是编辑中。
- 步骤：`update_pay_period` 写 `status = voided`、`void_reason`、`voided_at`、`voided_by`。名单、手工项、补差记录都留着不删（红线 2）。
- 日志：`void` / `pay_period` / `2027-01`："作废 2027-01 工资表（N 人）；原因：…"。
- 信号：作废之后**同一个月不能再建**（`UNIQUE (month)`），确认框要写明。

#### `refresh_members(month)`

- 事务：一个；第一件事 `ensure_editable`。
- 步骤：按规则重算名单（5.1 节），和库里的名单行（含 `active = 0` 的）比：
  - 规则里有、库里没有的 → 新增一行（`joined_by = rule`、`included = 1`）；
  - 规则里有、库里是 `active = 0` 的 → 重新激活（`active = 1`），**保留**它原来的计发开关、原因和 `joined_by`；
  - 库里 `active = 1`、`joined_by = rule`、规则里没有的 → `active = 0`（不删除，手工项留着）；
  - 两边都有的 → 更新 `pay_method` 和 `department_id`，计发开关、原因、说明一律保留（"已关掉的开关保留"）；
  - `joined_by = manual` 的行永远不因为"规则里没有"被置成 `active = 0`（手工加入是使用者的明确动作；移出只能用下面的 `remove_member`）；已经被 `remove_member` 置成 `active = 0` 的手工行，规则里没有他就一直留着，规则里以后有了（比如状态变了）才重新激活。
  然后 `recalculate_in`。
- 日志：`modify` / `pay_period` / `2027-01`："重新取名单 2027-01：新增 a 人、移出 b 人、重新进入 c 人；已关掉的计发开关 d 个保留"。
- 信号：返回 `MemberRefresh`，界面对话框逐项显示。

#### `set_included(month, employee, included, reason, note)`

- 事务：一个；第一件事 `ensure_editable`。
- 校验顺序：名单行存在且 `active`（"某不在 YYYY-MM 的名单里"）→ 关掉时原因必须是「不计发原因」字典里**启用**的取值（`check_dict`；空值报"关掉本月计发要选原因"）→ 恢复时忽略原因，`off_reason`、`off_note` 清空。
- 步骤：`update_pay_member`；`recalculate_in`。**不动档案里的状态**（二期方案 6.3）。
- 日志：`modify` / `pay_member` / `2027-01:<员工编号>`："2027-01 某某（工号）本月不计发（借调）；说明：…" / "…恢复本月计发"。
- 信号：关掉必须选原因；返回新的 `PayrollView` 之前界面先用 `payroll()` 刷新——本用例返回 `()`，界面上整行变灰靠重新取数。

#### `add_member(month, employee)`

- 事务：一个；第一件事 `ensure_editable`。
- 校验顺序：员工存在且没作废（`live_employee`）→ 不在名单里（已是 `active = 1` 报"某已经在 YYYY-MM 的名单里"）→ 发法：本月生效的那一段薪酬标准的发法；没有一段时按 `pay_model::default_policy(月末那天的状态)`；得到的是"不进工资表"→ "这个人按状态不进工资表，也没有现行有效的薪酬标准；确实要发请先到薪酬标准里登记"。
- 步骤：库里已有 `active = 0` 的旧行 → 更新它（`active = 1`、`joined_by = manual`、`included = 1`、原因清空）；没有就新增。`recalculate_in`。
- 日志：`register` / `pay_member` / `2027-01:<员工编号>`："2027-01 手工加入 某某（工号）"。

#### `remove_member(month, employee, reason)`

- 事务：一个；第一件事 `ensure_editable`。
- 校验顺序：原因非空（"移出名单要填写原因，原因会记进操作日志"）→ 名单行存在且 `active`（"某不在 YYYY-MM 的名单里"）→ `joined_by = manual`，否则"某某是按规则进名单的，不能手工移出；这个月确实不该发，请关掉本月计发并选原因"。
- 步骤：`update_pay_member` 置 `active = 0`，**不删除**，手工项留着（红线 2）；`recalculate_in`。之后的 `refresh_members` 不会把"手工移出、规则里又没有"的人带回来；规则里以后有了（比如状态变了）才会重新激活（上一条的规则）。
- 日志：`void` / `pay_member` / `2027-01:<员工编号>`："2027-01 把手工加入的 某某（工号）移出名单；原因：…"。

#### `member_diff(month)`

只读。二期方案 6.3 第 5 条的两份差异，每一处都要有解释：

- **在职名册里有、这个月没计发的人**（在职名册的口径同一期：档案现在的状态算不算在职，`crates/hr-app/src/records.rs:488-490` 的 `statuses_for(RosterKind::Active)`）：名单行 `included = 0` 的，解释是它的不计发原因名称；当月一天都不在职的（3.3 节第 5 步的判断），解释是"当月不在职（入职日期 ×× 或 离职日期 ××）"；其余进 `unexplained`。
- **计发了、但不在在职名册里的人**：内退的，解释"内退（固定月金额）"；当月离职、退休的，解释"当月离职"；`joined_by = manual` 的，解释"手工加入"；其余进 `unexplained`。

`unexplained` 不为空说明档案的状态或日期有问题（比如状态是"离职"却没有离职日期），界面照常显示，不拦任何操作。

#### `set_negative_note(month, employee, note)`

- 事务：一个；第一件事 `ensure_editable`。
- 校验顺序：名单行存在且 `active` → 说明非空（"请填写处理说明，说明会记进操作日志"）。
- 步骤：`update_pay_member` 写 `negative_note`。不重算（不改金额）。
- 日志：`modify` / `pay_member`："2027-01 某某（工号）实发为负的处理说明：…"。

### 4.2 工资表（`pay/entries.rs`，WP11）

#### `payroll(month)`

只读，页面的全部数据。

1. 取月份；没有报"还没有建立 YYYY-MM 的工资表"。
2. **已封账、已作废的月份只读存的格**：不装配、不干跑，`needs_recalc = false`，`problems`、`warnings` 为空（封账时已经拦住过）。已封账月份不重算（总纲 2.7）。
3. 编辑中的月份：`assemble` + `calculate` 一遍（干跑），得到 `needs_recalc`（3.5 节）、`problems`、`warnings`。
4. 行：每个 `active = 1` 的名单行，排序同一期名册（部门的排序值，再按工号，`crates/hr-app/src/rosters.rs:146-150`）。`employee_no`、`name` 取档案现值，`department` 按 `department_id` 翻译，`id_number_masked` 用 `ctx.mask` 掩码（同一期）；`off_reason` 是原因的**名称**（库里存字典编码，这里翻译）、`off_note` 照名单行（总纲 3.6）；`joined_by` 取名单行的 `joined_by`（按规则带出的是 `JoinSource::Rule`、手工加入的是 `JoinSource::Manual`——界面按它决定"移出名单"对哪一行开放，总纲 3.6 `PayLineView.joined_by`、3.1.5；枚举 `JoinSource { Rule, Manual }` 定义在 `domain.md` 1.2 的 `pay_model.rs`）；`amounts`、`system`、`texts`、`overrides` 取存的格（`pay_entries`），没有的格是 `None`。
5. `totals`：计发的人存的格按项目编码求和（只是求和，不是公式）。
6. `shared_tax_periods`：和本月同一个税款所属期、**编辑中**的其他月份；`adjustment_net`：本月没作废的补差按人求和。

`payroll()` 的主体写成 `payroll_view_in(conn, ctx, month)`，`set_entries` 在自己的事务里也调它来返回新的视图。

#### `calculate_payroll(month)`

- 事务：一个；第一件事 `ensure_editable`。
- 步骤：`recalculate_in`——全月性的错（缺参数）照常报错、什么都不写。
- 日志：`calculate` / `pay_period` / `2027-01`："计算 2027-01：N 人，M 人有问题"。
- 信号：返回 `CalcReport`。

#### `preview_entries(month, changes)`

只读。同一个人同一项目出现多次时后者为准。每个改动按顺序校验，前一条不过就不再查后面的：

1. 月份存在，且是编辑中的（否则报和 `ensure_editable` 相同的那句话——预览也不让改已封账的月份）。
2. 员工在名单里且 `active`：否则这一格记问题"不在本月的名单里"。
3. 这个人本月计发：否则"本月不计发的人不能编辑"。
4. 项目存在且启用：否则"没有这个工资项目"。
5. 项目的来源是手工：否则"「固定工资」是按公式算的，不能直接修改"；`income_tax` 另说一句"「代扣个人所得税」只能在税额核对里按扣缴端的数修改"（总纲 1.5 第 5 条）。
6. 文字项看 `text`；金额项用 `money::parse_cents(amount_text)`（`crates/hr-domain/src/money.rs:21-38`）解析，`None` 表示清空，解析不了记"不是金额，请写成 1234.56 这样的数字"。
7. 扣款项不能为负（默认口径问题 4）："扣款项请填正数，系统当扣款项处理"。
8. 按项目的取整方式取整（`payroll::round_item`），取整后变了就把这一格的 `rounded` 记成真、`rounded_cells` 加一，写入的是取整后的数。

返回 `EntryEditPreview`（总纲 3.6）：`cells` 每一格一行，带工号、姓名、项目名称（界面不拿编码去对名称），金额项给旧值、新值，文字项给旧文、新文，有问题的带 `problem`；`changes` 是**校验之后要去写的那一份**（同一个人同一项目去重后的），确认后原样交给 `set_entries`，粘贴和按文件导入都不用自己拼回去（修订版加）。不写库。

#### `set_entries(month, changes, source)`

- 事务：一个；第一件事 `ensure_editable`。
- 步骤：同一段校验再跑一遍；有任何一格有问题 → `AppError::Issues`（每条的 `field` 是 `"cells"`，文字是"某（工号）的「考勤扣款」：…"），**整批不写**、事务撤销。全部通过：金额项写 `amount_cents`（清空写 NULL）、`system_cents = NULL`、`origin = manual`；文字项写 `text_value`。然后 `recalculate_in`（缺参数时见 3.5 节"算不出来怎么办"）。
- 日志：`modify` / `pay_entry` / `2027-01`："修改 2027-01 工资表：3 人 6 格（考勤扣款、驻村补贴）；来自粘贴"。来源就是 `source` 参数（`Single` 单格 / `Pasted` 粘贴 / `Imported` 导入，总纲 3.6），它只用来记日志。
- 信号：返回 `EntryEditReport`（新的 `PayrollView`、写入的格数、被取整的格数、来源）。单格编辑、整块粘贴、按模板导入最后都走它（总纲 3.7）；撤销是界面再提交一次"改回原值"。

#### `clear_override(month, employee, item_code)`

- 事务：一个；第一件事 `ensure_editable`。
- 校验顺序：这一格存在且 `origin = override`（否则"这一格没有被改成扣缴端的数"）。
- 步骤：`amount_cents = system_cents`、`origin = calculated`；`recalculate_in`。
- 日志：`modify` / `pay_entry` / `2027-01:<员工编号>`："2027-01 把 某某（工号）的「代扣个人所得税」恢复成系统计算的数"。

### 4.3 薪酬标准（`pay/standards.rs`，WP12）

#### `salary_standards(employee) -> Vec<SalaryStandardRow>`、`current_salary_standard(employee, month)`

只读。前者含作废的（界面"历史几段"要显示），按员工、生效月份；每一行是总纲 3.6 的 `SalaryStandardRow { standard, employee_no, name, department }`——工号、姓名、部门名称由服务层翻译好（总纲 1.5 第 10 条，修订版），部门取档案上现在的，档案已作废的人也在清单里（他的历史几段还要能看）；后者是 `effective_segment`。

#### `save_salary_standard(standard: &mut SalaryStandard) -> Vec<String>`

- 事务：一个。不调 `ensure_editable`（不针对月份）。
- 校验顺序：
  1. 员工存在且没作废。
  2. 发法、生效月份合法；`amount_cents` 不为负。
  3. 来源：新建时一律写成 `manual`（`early_retirement` 只由办内退的用例写，5.4 节）。
  4. 不重叠：把新的一段和这个人其余没作废的各段交给 `payroll::check_segments`（总纲 3.3），重叠时报"某的薪酬标准在 YYYY-MM 有两段，请把起止月份填清楚"。**例外**先处理——"接在后面"的自动衔接（二期方案 3.2 的简化版）：新的一段生效月份晚于这个人生效月份最晚的那一段 P，而且 P 没有截止或截止不早于新的生效月份 → 服务层先把 P 的截止改成新的生效月份的上一个月（`YearMonth::previous()`，`crates/hr-domain/src/dates.rs:58-61`），再查。在中间插一段的，使用者自己把两头填对，系统只负责查不重叠。
  5. 截止月份不早于生效月份（`check_segments` 里）。
- 步骤：新增（编号回填到 `standard.id`）或修改；衔接的更新；日志；追溯提示。
- 追溯提示（只提示、不拦，默认口径问题 28）：已封账的工资月份里，月份落在这一段的范围内（没有截止就算到已封账的最晚月份）、而且这个人在那个月是计发的 → 返回"已封账月份的工资不变。"（二期方案 5.6 的原句）。要不要顺手算"按新数据重算那几个月和已发的差额"见第八节（算法：取那个月的快照文档，把它里面的薪酬标准换成新的一段，`calculate` 一遍，比实发；只算直接差额，不含对以后月份个税累计的影响）。
- 日志：新增 `register`、修改 `modify`，对象 `salary_standard`，编号是记录编号："登记 某某（工号）的薪酬标准：自 2027-01 起按年薪制" / "修改 某某（工号）的薪酬标准：自 2027-03 起按固定月金额，原来的一段截止到 2027-02"。不写金额。

#### `void_salary_standard(id, reason)`

- 事务：一个。
- 校验顺序：原因非空 → 记录存在且没作废。
- 步骤：作废。作废的是这个人最晚的一段 W、而它前面最近的一段 P 的截止正好是 W 的上一个月 → 把 P 的截止清掉（"作废现行的一段后，前一段恢复成一直有效"，总纲 WP12）。P 的截止是自动衔接留下的还是使用者自己填的，库里分不出来，一律按这条办；作废的不是最晚的一段时不碰别的段（中间空出来的月份没有标准，是事实）。
- 日志：`void` / `salary_standard` / 编号："作废 某某（工号）自 2027-03 起的那一段薪酬标准；原因：…"。

### 4.4 个税资料（`pay/tax_data.rs`，WP13）

#### `tax_deductions(employee) -> Vec<TaxDeductionRow>`、`tax_openings(tax_year)`

只读。前者含作废的；每一行是总纲 3.6 的 `TaxDeductionRow { record, employee_no, name, department }`——工号、姓名、部门名称由服务层翻译好（修订版），部门取档案上现在的。

#### `save_tax_deduction(record: &mut TaxDeduction) -> Vec<String>`

- 事务：一个。不调 `ensure_editable`。
- 校验顺序：
  1. 员工存在且没作废。
  2. 扣除项目在「扣除项目」字典里且启用（`check_dict`）。
  3. 每月金额不为负。
  4. 有截止时截止不早于起始（都是税款所属期）。
  5. 同一个人同一种扣除的各段不重叠：和其余没作废的比，重叠报"某的「住房贷款利息」在 2026-03 到 2026-12 已经有一条，和这次的 2026-06 到 2027-05 重叠"。
  6. 提醒（不拦）：每月金额超过参考标准（`tax.deduction_standards` 里这一种的数，按本期取值；标准是参考不是上限）→ 返回值里带一句"「住房租金」的现行参考标准是每月 ×× 元，你填的是 ×× 元，请核对"。
- 步骤：新增（编号回填到 `record.id`）或修改；日志；追溯提示。
- 追溯提示（只提示、不拦）：已封账的工资月份里税款所属期落在这一段的范围内、并且晚于这个人本年度期初累计数的截至月份的 → "这段日期落在已封账的月份：已封账月份的工资不变，从当前编辑中的月份起按累计数补扣回来。"（二期方案 5.6 的原句；编辑中月份的个税按累计数变少，是 `calculate` 按 3.4 节第 4、6 步装配的扣除额自然算出来的。）起始月不晚于期初累计数的截至月份的那一段**不会**补扣（3.4 节第 4 步，第八节 C18），提示里多一句："起始月不晚于 ××××-×× 的那一段期初数里已经算过，以扣缴端的数为准；要补请修改期初累计数"。
- 日志：新增 `register`、修改 `modify`，对象 `tax_deduction`："登记 某某（工号）的扣除：住房贷款利息，税款所属期 2026-03 至 2026-12"。不写金额。

#### `void_tax_deduction(id, reason)`

原因必填；作废；日志 `void` / `tax_deduction`："作废 某某（工号）的扣除：住房贷款利息，税款所属期 2026-03 至 2026-12；原因：…"。

#### `tax_opening_drafts(tax_year, as_of_month) -> Vec<TaxOpeningDraft>`

只读（总纲 3.6，修订版加；0.2 第 12 条）。给期初累计数小向导（`ui.md` 2.3.2）的核对步用：每个没作废的员工一条 `TaxOpeningDraft { employee, employee_no, name, department, months_employed_default, recorded }`——工号、姓名、部门名称由服务层翻译好，`recorded` 是 `tax_opening` 里这一年有没有他这一条。`months_employed_default` 是**技术上的默认做法**：从 `max(本纳税年度 1 月, 最初入职月份)` 到 `as_of_month` 的月份数（入职晚于 `as_of_month` 的是 0），不超过 `as_of_month` 的月份数；它只是个起点，保存时同样过下面的 `check_opening`。最初入职日期取 `first_entry_date`，没有时取 `company_entry_date`（同 3.2 节）。

#### `save_tax_openings(tax_year, rows) -> TaxOpeningReport`

结构照总纲 3.6：`TaxOpeningReport { written: usize, warnings: Vec<TaxOpeningWarning> }`，`TaxOpeningWarning { employee, employee_no, name, message }`（修订版：提醒带工号、姓名，界面要显示姓名，总纲 1.5 第 10 条）。

- 事务：一个。
- 校验顺序（每一行；有任何一行是错误就整批不写）：
  1. 员工存在且没作废；清单里同一个员工出现两次时后者为准。
  2. `tax::check_opening(&row, &params)`（`domain.md` 1.3、3.1）返回 `Err` 的，是不能保存的错误，文字来自领域层：`as_of_month` 的年份和 `tax_year` 不一致；`months_employed` 大于 `as_of_month` 的月份数（1 月最多 1、12 月最多 12）；任何一项累计金额是负数。按人收集成 `AppError::Issues`：**每条的 `field` 是那个人的工号**、文字前面带"某（工号）："（和 `save_adjustments` 一样，总纲 3.6 第 2 轮修订——界面据此选中那个人），不是统一的 `"tax_opening"`。
  3. `params`（`domain.md` 3.1 的 `check_opening`、总纲 3.6 都定了）：按税款所属期 = `as_of_month.0` 用 `pay_rule::effective` 只取**两个个税键**——`tax.basic_deduction`、`tax.withholding_table`——各过 `pay_rule::validate_rule`，再用 `money::parse_cents` 解析减除费用、`pay_rule::parse_withholding_table` 解析预扣率表，拼成 `TaxParams`；**不走**要取齐全部参数的 `pay_rule::resolve`（它要十几个键齐全，缺一个无关的规则也会让"期初的累计已预扣税额比按累计算的还多"这条提醒被跳过）。期初数是截至那一期的累计，核对它的税额要用那一期的税率表。
     这两个键在那一期没有版本、或者版本解析不出来时：`check_opening` 的签名要 `&TaxParams`，照字面"不调它"的话，连那三条 `Err` 也一并放过了，负数、错年度的期初数就这么存进去——总纲 3.6"每一行都过 `check_opening`"就落空了（契约原话没说圆的地方）。所以这时**改用参考值**拼 `TaxParams` 再调它：`pay_rule::default_value` 的这两个键（减除费用 `5000.00`、二期方案 5.4 的七级表，总纲 3.5），同样过 `validate_rule` 和解析。三条 `Err` 照查，录入不被参数拦住；"月份数是 0 而累计收入不为 0"照出；"比按累计算的还多"这条按参考值算，返回的提醒文字后面加一句"（按参考的个税参数算的，工资规则里还没有设置截至那一期的个税参数）"，由使用者自己判断。这样服务层不重复领域层的任何一条检查、不自己拼一句错误文字。**给领域分册的建议**（不改也能做）：把签名改成 `check_opening(opening, params: Option<&TaxParams>)`，`None` 时只跳过依赖参数的那一条提醒——那才是总纲 3.6 原话的意思；它改了，服务层就删掉参考值这一段、改成传 `None`。
- 步骤：`tax_opening(employee, tax_year)` 有就改、没有就加；**清单里没有的人不动**。`source` 写 `typed`（0.2 第 3 条）。
- 日志：`modify` / `tax_opening` / 年度文字 `"2026"`："保存 2026 年度个税期初累计数：N 人（录入）"。
- 信号：返回 `TaxOpeningReport`。`warnings` 是 `check_opening` 返回 `Ok(Some(提醒))` 的那些人，每条是带工号、姓名的 `TaxOpeningWarning`（"期初的累计已预扣税额比按累计收入算出来的还多，请核对""任职受雇月份数是 0 而累计收入不为 0"）——**不拦**，保存之后由界面显示。

### 4.5 工资规则与工资项目（`pay/rules.rs`，WP14）

#### `pay_rules()`

只读。按 `pay_rule::RULES` 的顺序每个键一条 `PayRuleView`：`current` 按"今天"所在的月份取（工资规则用 `PayMonth::of(today)`、个税参数用 `TaxPeriod::of(today)`，`today` 取 `ctx.today`），`reference` 是 `pay_rule::default_value`，`versions` 没作废的新在前，`voided` 另列。

#### `save_pay_rule(key, effective_from, value, note)`

- 事务：一个。
- 校验顺序：`pay_rule::spec(key)` 有（否则"没有名为「key」的参数"）→ `pay_rule::validate_rule(key, value)`（错误文字来自领域层，总纲 WP14 的要求）。
- 步骤：同键同生效月份、没作废的已有 → 改它的值和说明（覆盖）；否则新增（`note` 写依据哪份文件）。
- 日志：`parameter` / `pay_rule` / 键："设置「固定工资比例」：自 2026-01 起"。不写值（同一期改参数的做法，`crates/hr-app/src/system.rs:81-117`）。

#### `void_pay_rule(id, reason)`

原因必填；作废后 `pay_rule::effective` 跳过作废的，取值回到前一版。日志 `void` / `pay_rule` / 键："作废「固定工资比例」自 2026-03 起的那一版；原因：…"。

#### `pay_items()、save_pay_item(item: &mut PayItem) -> bool`

- `pay_items()` 只读，含停用的。
- `save_pay_item`：一个事务。校验顺序：
  1. 名称非空；种类是「工资项目类别」字典里的编码。
  2. 编码：带了就原样用，只能是小写字母、数字、下划线（它是程序里当键用的，`amounts`、快照里都按它找），重复了由唯一约束报"这个编码已经被别的项目占用"；**`code` 为空（新增）时由服务层起**（总纲 3.6，修订版；界面不设编码一栏）：前缀走常量 `codes::pay_item::CUSTOM_PREFIX`（值 `custom_`；定义在 `crates/hr-domain/src/model.rs` 的 `codes` 模块里加的子模块 `pay_item`——`:574` 是 `pub mod codes`，一期 `codes::dict` 也在那里；WP1 加，总纲 3.2、8.7 对评审"服务 2"的裁定）加三位流水号——`custom_001`、`custom_002`……取库里已有编码里这种样子的最大号加一，没有就从 `001` 起；停用的项目也占号。起好之后回填到 `item.code`，保存后能按编码取到（总纲 WP14 的验收）。
  3. 修改预置且程序依赖的项目（`builtin`）时，编码、种类、来源、公式槽一律沿用库里的，提交上来的不同也不改（同一期 `save_dict_item` 沿用编码的做法，`crates/hr-app/src/catalog.rs:362-370`）。
  4. 来源不是"公式"的项目公式槽必须为空；是"公式"的必须有一个槽。
  5. 停用：`builtin` → "「固定工资」是程序要用到的项目，不能停用"；公式槽非空 → "带公式的项目不能停用"（总纲 WP14、WP32）。
  6. 公式槽被别的启用项目占着：`insert` / `update` 的唯一约束错误（`pay_item_formula_unique`）由 `explain_write_error` 转成"这个公式已经由「××」在用，同一个公式只能有一个启用的项目"。
  7. `export_header`、`export_column` 原样存（导出时表头空着用 `name`，4.10 节；并成一列的项目里排在前的那个才填表头，总纲 3.1.1）。
- 日志：`dict_maintain` / `pay_item` / 编码："新增工资项目「交通补贴」" / "修改工资项目「交通补贴」"。返回是不是新增。

### 4.6 一次性发放与补差（`pay/adjustments.rs`，WP15）

#### `adjustments(month) -> Vec<AdjustmentRow>`

只读。本月的全部记录（含作废的），按登记先后；每一行是总纲 3.6 的 `AdjustmentRow { record, employee_no, name }`——工号、姓名由服务层翻译好（修订版，总纲 1.5 第 10 条）。

#### `save_adjustment(adjustment: &mut PayAdjustment)`

- 事务：一个；第一件事 `ensure_editable(adjustment.period_id)`（只能挂在编辑中的月份）。
- 校验顺序（下面各条写成 `validate_adjustment_in(tx, ctx, &adjustment)`，`save_adjustments` 对每个人逐条用它）：
  1. 员工在这个月的名单里、`active`、本月计发（否则"某不在 YYYY-MM 的名单里或本月不计发，补差要挂在计发的人名下"）。
  2. 种类和金额的正负号：补发必须为正、补扣必须为负、一次性发放不能为 0（总纲 3.1.7）；**税款差额可正可负**——正数是退还多扣的税款，负数是补收少扣的税款（补充口径 C）。补扣的负号由界面取（总纲 1.5 第 11 条），这里只认符号。
  3. 计税方式：选"单独计税"而追加包还没做 → "单独计税第 1 步还没有做，请选并入当月或不计税"（默认口径问题 2）；选"不计税"必须选名目（四个之一），选别的计税方式时名目为空；**税款差额的计税方式固定是"不计税"**，传进来的不是就拦下（"税款差额不计税，请把计税方式改成不计税"）。
  4. 关联的原月份：补发、补扣必填、存在、不是本月；一次性发放可以空；**税款差额必填、而且必须是一个已封账的月份**（否则"税款差额要关联一个已封账的月份；这个月自己的差异在税额核对里处理"）。
  5. 税款差额的名目和符号要对得上：正数必须是"退还多扣的税款"、负数必须是"补收少扣的税款"（否则"退还多扣的税款金额要填正数；补收少扣的税款要填负数"）。
  6. **退还的上限**（税款差额、金额为正时；总纲 8.7、补充口径 C——不按 0 计，保存时就拦）：取原月份这个人生效的 R——`pay_entries(原月份)` 里他「代扣个人所得税」那一格的 `amount_cents`（封账后写不进去，就是存下的 R；和 4.7 节取生效的 R 是同一个来源；那一格是空的按 0 计）——减去挂在原月份上、他名下、没作废、而且所在月份没作废的税款差额的金额之和（`tax_differences_for_origins(&[原月份])` 再按员工编号筛；**修改一条已有记录时排除它自己**）。金额超过这个数就拒绝："YYYY-MM 在系统里实际扣了 ××.×× 元，最多还能退 ××.×× 元；差得比这还多，说明差异不止出在那一个月，请按月份分开登记"，一笔都不写（`save_adjustments` 里有一人不过就整批不写）。上限按正常数据不会小于 0（每一笔登记时都过了这一条）；真小于 0 时按 0.00 说。补收（负数）没有上限：它只会让那个月的已预扣税额变大。有了这一条，3.4 节装配出的已预扣税额不会是负数，领域层 `tax_for_period` 对负数的检查只是第二道。
  7. 原因非空。
  8. 两个勾选（总纲 8.7 对评审意见 2 的裁定）：选"不计税"时名目必填，`in_gross`、`in_union_base` **一律写 0**——服务层不信任提交上来的勾选（二期方案 5.6"不计税的款项不进应发、不计工会经费"；税款差额也是不计税的）；选别的计税方式时名目为空，两个勾选按表单填的写。
- 步骤：新增（编号回填到 `adjustment.id`）或修改；`recalculate_in`（并入当月的补发让 R 变、J 不变；不计税的让 V 变、R 不变；税款差额只进实发——都在 `calculate` 里）。
- 日志：`adjust` / `pay_adjustment` / 记录编号："2027-01 给 某某（工号）登记补发（并入当月），关联 2026-11；原因：补发 11 月调薪差额" / "2027-01 给 某某（工号）登记税款差额（退还多扣的税款），关联 2026-12；原因：…"。不写金额。

#### `save_adjustments(month, template, employees) -> usize`

- 事务：一个；第一件事 `ensure_editable(month)`（总纲 3.6，修订版加：一次给多个人登记同样的一笔）。
- 步骤：对 `employees` 里的每个人（按传入的顺序），用 `template`（总纲 3.6 的 `AdjustmentTemplate`：种类、金额、计税方式、名目、两个"是否"、原因、原月份）拼一条 `PayAdjustment { period_id = month, employee_id = 这个人, 其余照 template }`，逐个过上面同一段 `validate_adjustment_in`。`employees` 里**同一个人出现两次**时直接拒（"某某（工号）在名单里出现了两次，请只留一行"）：上面的上限是按库里已登记的数判的，同一个人的两笔各自都过、合起来会超。**有任何一人不过就整批不写**——`AppError::Issues`，每条的 `field` 放那个人的工号（界面好标出来），文字是"某某（工号）：…"。全过才逐条 `insert_pay_adjustment`，`recalculate_in` 只调一次，记一条日志。
- 日志：`adjust` / `pay_adjustment` / 月份："2027-01 给 某某、某某等 N 人登记了同样的一笔补发（并入当月），关联 2026-11；原因：…"（不超过 3 人时全列姓名，多了列前两个加"等 N 人"）。
- 信号：返回登记了几人。

#### `void_adjustment(id, reason)`

- 事务：一个；第一件事 `ensure_editable(记录的 period_id)`——所属月份已封账时被拒（总纲 3.1.7"由触发器拦"）；原因必填。
- 步骤：作废；`recalculate_in`（R、V 恢复）。
- 日志：`void` / `pay_adjustment`："作废 2027-01 给 某某（工号）登记的补发（并入当月）；原因：…"。

### 4.7 和扣缴端核对税额（`pay/tax_check.rs`，WP16）

每月的顺序（二期方案 5.4）：系统计算 → 在扣缴端算出本期税额并录进来 → 逐人比对 → 有差异的先补录输入、重算 → 仍有差异的按扣缴端的数改 R → 封账 → 发放。服务层对应的用例和整条流程：

| 步 | 界面上的动作 | 服务层用例 | 做完的样子 |
|---|---|---|---|
| 1 | 点"计算" | `calculate_payroll` | 公式格有了数 |
| 2 | 录入或导入扣缴端算出的本期税额 | `set_agent_tax`，或 `preview_agent_tax_import` → `apply_agent_tax_import` | 每人名单行上记下了扣缴端的数 |
| 3 | 打开"税额核对" | `tax_check` | 逐人三列：系统数、生效的 R、扣缴端数，和差额 |
| 4 | 看差异清单 | 同上，`rows` 里差额不为 0 的 | 界面提示"先补录扣除等输入、重算" |
| 5 | 补录扣除、薪酬标准等，再点"计算" | 4.3、4.4 的保存用例 + `calculate_payroll`，再 `tax_check` | 差异消失的行从清单里去掉 |
| 6 | 仍有差异的，点"按扣缴端的数改 R"并确认 | `apply_agent_tax` | R 变成扣缴端的数，格角上有记号（`overridden`），实发按它重算 |
| 7 | 封账 | `close_check` → `close_period` | `tax_diffs` 为空才过得去 |

#### `set_agent_tax(month, figures, source) -> usize`

- 事务：一个；第一件事 `ensure_editable`。
- 校验顺序：
  1. 这个月必须是它的税款所属期里**最后一个**工资月份（`pay_periods_in_tax_period` 里不含已作废的、月份最大的）：否则"这个税款所属期的扣缴端税额要录在后一笔 ×× 月上，扣缴端给的是这一期合起来的数"（二期方案 7.3）。
  2. 每个员工在名单里、`active`、本月计发（不计发的人没有税额："某本月不计发，不会有扣缴端的税额"）。
  3. 每个税额不为负。
  4. 同一个员工出现两次时后者为准。
- 步骤：`update_pay_member` 写 `agent_tax_cents`、`agent_tax_at`、`agent_tax_by`、`agent_tax_source`（`typed` 或 `imported`）。**不重算**——录入扣缴端的数不改变任何金额。
- 日志：`tax_check` / `pay_period` / 月份："录入 2027-01 的扣缴端税额：N 人（手工录入）"。
- 信号：返回写入的人数。

#### `tax_check(month) -> TaxCheckView`

只读。已封账的月份也能看（事后查）。比对以税款所属期为单位：

- `siblings`：同一税款所属期里工资月份在本月之前、**已封账**的月份。
- 每个计发的名单行一条 `TaxCheckRow`。本月是这一期的最后一笔时，三列都是这一期合起来的数：`system_cents` = 各月份的系统数之和——本月取 `pay_entry.system_cents`，已封账的前几笔取**它们自己那几个月 `pay_entry` 里「代扣个人所得税」那一格的 `system_cents`**（封账后工资表写不进去，这个数不会再变；被改成扣缴端的数的那一格上它就是留着的系统数。不取快照：快照里只有生效的 R，没有系统数）；`stored_cents` = 各月份生效的 R 之和（本月取 `amount_cents`，已封账的前几笔取同一格的 `amount_cents`），`agent_cents` = 名单行上的扣缴端数，`diff_cents` = 扣缴端数 − 生效的 R；`overridden` 是本月的 R 是不是 `override`。
- 本月后面还有同一期的月份时，`agent_cents` 全是空（数录在后一笔上），三列只有本月自己的数。
- `unresolved`：有扣缴端数、差额不为 0 的行数。

#### `apply_agent_tax(month, employees) -> usize`

- 事务：一个；第一件事 `ensure_editable`。
- 校验顺序：
  1. 本月是这一期的最后一笔（同上，不含已作废的月份）。
  2. 同一期排在前面的月份都已封账：否则"同一税款所属期的 ×× 月还没有封账，先封账它，再按扣缴端的数改 R"（0.2 第 7 条）。
  3. 每个指定的员工在名单里、计发、录了扣缴端税额（"某还没有录入扣缴端税额"）。
  4. 新的 R = 扣缴端的数 − 同期前几笔的 R 之和；算出来是负数 → "扣缴端的数比前几笔已经扣掉的还少，不能用，请先核对录入的数"。
- 步骤：对每个人找他 `income_tax` 那一格（没有就新建）：`amount_cents = 新的 R`，`system_cents` 不动，`origin = override`；然后 `recalculate_in`（扣款合计、税后工资、工会经费、实发按改过的 R 重算，靠 0.2 第 1 条）。要恢复系统数用 `clear_override`（4.2 节）。
- 日志：`tax_check` / `pay_entry` / 月份："2027-01 按扣缴端的数修改了 N 人的代扣个人所得税（某某、某某）"。
- 信号：返回改了几人；界面确认框列出这些人。

**留痕靠什么**：每一步都有操作日志（录入 `tax_check`、改 R `tax_check`、补录的保存各有日志）；快照的 `document_json` 里带着这个人封账前的扣缴端税额（`EmployeeTaxContext.agent_tax_cents`）；改过的格 `origin = override`、`system_cents` 留着系统数，封账之后也能看出哪一格是按扣缴端的数发的。

**封账之后才发现的差异**（补充口径 C）：已封账月份的 R 改不了。在编辑中的月份给这个人登记一笔"税款差额"（4.6 节），实发里退还或补收现金差额；以后各期装配累计时，原月份的已预扣税额按"存下的 R − 税款差额之和"算（3.4 节第 3 步），累计跟着扣缴端走。

### 4.8 封账、发放日期更正、快照复算（`pay/closing.rs`，WP17）

#### `close_check(month) -> CloseCheck`

只读。返回总纲 3.6（修订版）的 `CloseCheck { month, blockers, needs_recalc, tax_diffs, without_agent_tax, negative_rows, this_month, previous, changes, must_close_first }`。每一条拦住的原因是一条 `DomainError`，`field` 都是 `"close"`（总纲 2.3），文字直接显示。`must_close_first` 是第 8、9 条成立的那些月份，从小到大排、去重（总纲 3.6 第 2 轮修订；界面分册 5.6 按它画"去封 ×× 月"的按钮，点了页面切到那个月份）。按这个顺序查（括号里是总纲 3.6 的编号）：

1. 取月份；状态不是编辑中 → `AppError::Message`（已封账 / 已作废）。
2. **没算过**（①）：`calculated_at` 为空 → 拦住："还没有计算过，请先点「计算」"；`needs_recalc = true`。这一条成立时第 3～5、7 条不查（都要有计算结果才有意义），第 6、8、9 条照查。
3. **算完又改了输入**（②）：装配一遍、`calculate` 一遍，和存的公式格逐项比（不含 `override` 的格，3.5 节）→ 有不同 → 拦住："计算之后又改了薪酬标准、扣除记录或参数，结果不是最新的，请重新计算"；`needs_recalc = true`。`calculate` 返回 `Err`（全月性的错：算工资要用的某个参数现在一个版本都没有，3.5 节"算不出来怎么办"）也拦住——文字就是领域层那一句"还没有设置「××」，请到工资规则里填入并核对"（总纲 2.4），装成 `DomainError::new("close", 文字)`（`crates/hr-domain/src/error.rs:20`；领域层那一条的 `field` 是参数的键，这里换成 `close`，总纲 2.3），`needs_recalc = true`；这时第 4 条没有干跑的结果、不查，第 5、7 条看的是库里存的格和扣缴端的数，照查。
4. **有人算不出来**（③）：干跑的 `problems` 加装配时跳过的人 → 每人一条："某（工号）：没有现行有效的薪酬标准"……
5. **税额核对有未处理的差异**（④）：`tax_check` 里差额不为 0 的行 → 每人一条："某（工号）的个税和扣缴端相差 ××.×× 元（系统 ××.××，扣缴端 ××.××）：先补录扣除等输入并重算，仍有差异的用「按扣缴端的数改 R」"；`tax_diffs` 是这些行。
6. **没有扣缴端税额**（⑤，只查本期的最后一笔）：本月是它的税款所属期里最后一个工资月份时（和 `set_agent_tax` 第 1 条同一个判断，不含已作废的月份），计发的人里 `agent_tax_cents` 为空的有 N 个 → 一条："有 N 人没有录入扣缴端税额；确实拿不到的，封账时在说明里写明原因"；`without_agent_tax = N`。本月后面还有同一期的月份时不查这一条、也不用写说明（扣缴端的数录在后一笔上，4.7 节），`without_agent_tax = 0`。这一条在 `close_period` 的说明非空时不算拦住的原因（0.2 第 10 条）。
7. **实发为负又没填说明**（⑥）：实发小于 0、`negative_note` 为空的 → 每人一条："某（工号）的实发工资为负（−××.×× 元）：请填手工处理的说明，或记成欠扣、下个月做一笔不计税的补扣，之后再封账"；`negative_rows` 是全部实发为负的行（填没填说明的都在，供确认框显示）。
8. **同一税款所属期的封账顺序**（⑦，补充口径 D）：和本月同一期、工资月份在本月之前、还没封账的月份 → 拦住："和本月同一个税款所属期的 ×× 月还没有封账，同期的几笔要合并计算，请先封账它"（0.2 第 7 条）；成立的每一个月份进 `must_close_first`（一条拦住的原因配一个月份；几个月都成立时每月各一条）。
9. **税款所属期在前的月份还没封账**（⑧，补充口径 D）：本纳税年度里税款所属期早于本期、状态还是编辑中的月份 → 拦住："× 年 × 月（税款所属期 ××××-××）还没有封账，个税按税款所属期先后累计，请先封账它"（0.2 第 7 条）；成立的每一个月份也进 `must_close_first`。不拦的话，本月装配 `history` 时少了那一期的累计，等那一期封了账，本月存的数就是错的，而且改不回来。两条都查完再给 `must_close_first` 排序（工资月份从小到大）并去掉重复的月份。
10. **给确认框的汇总**（修订版，总纲 3.6；第 2 轮修订加了 `status`、`must_close_first` 和阈值的来源）：
    - `this_month`：本月的 `MonthTotals { month, status, member_count, included_count, totals }`——`month` 是这个工资月份，`status` 是它现在的状态（走到这里恒为编辑中，照实填），`member_count` 是 `active` 的人数（**含不计发的**），`included_count` 是计发的人数，`totals` 是计发的人存的格按项目求和（只是求和，不是公式；确认框列"应发合计、代扣合计、实发合计"）。两个口径的人数分开写（`delivery.md` 5.3 的 ④）。
    - `previous`：上个月的同一组数——工资月份是本月上一个月的那个月份，存在而且没作废才有，否则 `None`（没有对比）；它还在编辑中时照样给（数是它现在存的格，是不是拦由第 9 条管），`status` 就填它的状态——界面看到是编辑中就写一句"上个月还没封账，数字还会变"（总纲 3.6、界面分册 5.6）。已作废的上个月不算"上个月"（没有对比）。
    - `changes`：每个项目一行 `TotalChangeRow { item_code, item_label, last_cents, this_cents, change_cents, change_ratio, notable }`。`last_cents` 是上个月这一项的合计（上个月没有这一项、或者没有上个月时 `None`），`this_cents` 是本月的，`change_cents = this − last`（上个月没有这一项时 `None`），只列本月或上个月的合计里有的项目，名称取 `pay_item.name`。
    - **变化的比例和"变化大"**（比例全用 `Decimal` 算，不碰浮点——红线 6；整数分先用 `Decimal::from` 转成按分计的 `Decimal`）：上个月的合计是 0 时不算，`change_ratio = None`；上个月没有这一项时三个都是 `None`。否则比例 = `|change| ÷ |last|`（取绝对值：补发补扣这类合计可能是负数，比例只说变化的幅度，方向看 `change_cents` 的正负），换成百分数、用 `round_dp_with_strategy(1, RoundingStrategy::MidpointAwayFromZero)` 四舍五入到一位小数（和金额取整是同一个策略，`crates/hr-domain/src/money.rs:32`；库是 `rust_decimal` 1.43.0，`src/decimal.rs:1502`），再按固定一位小数写成文字加 `%`——`12.3%`、`12.0%`（总纲 3.6：百分数的文字、保留一位小数）。**标不标黄按这个取整之后的百分数和阈值比**，界面上显示多少就按多少判，免得显示 `10.0%` 却不标黄（本分册的默认做法，待评审）。比例不小于阈值，或者上个月是 0 而本月不是 0，`notable = true`。
    - **阈值的来源**：`pay.close_change_ratio`，取自**同一个月 `resolve` 的结果**（总纲 3.3 `resolve` 的说明、3.6、8.7 评审意见 3）——第 3 条装配出 `input` 之后，先调一次 `pay_rule::resolve(&input.rules, input.month, input.tax_period)`（和 `calculate` 里那一次是同样的三个参数，封账确认框和计算看到的是同一份规则，不另外按 `pay_rule::effective` 取一遍），取它的 `close_change_ratio`。它返回 `Err` 就是全月性的错，按第 3 条拦住；第 2 条已经拦住、第 3 条不查时没有做这次 `resolve`。两种情形下 `changes` 照列，`notable` 全为 `false`（没有阈值可比，不猜）。这个键没有任何版本时 `resolve` 给参考值 0.10、不报错（总纲 3.3 的第二个例外、3.5）：它只管标黄，不能因为使用者没点"填入"就封不了账。

#### `close_period(month, pay_date, note) -> CloseReport`

- 事务：一个。不调 `ensure_editable`（只对编辑中的月份）；状态不是编辑中 → `AppError::Message`。
- **完整步骤**（都在同一个事务里，任何一步出错全部撤销）：
  1. **再查一遍**：调和 `close_check` 同一段代码（`close_check_in(tx, ctx, period, note)`，说明非空时去掉第 6 条）。有拦住的原因 → `Err(AppError::Issues { errors: 拦住的原因 })`，什么都不写。封账前的检查和封账本身用同一段代码，免得查的和写的不是一回事。
  2. **写结果**：`recalculate_in`——最后写一遍公式格，保证库里存的格就是下面快照里那份输入算出来的（第 1 步已确认一致，这一遍不会改变任何数）。让它把装配好的输入返回来，第 3 步直接用。
  3. **写快照**：对每个进了输入的人：`SnapshotDoc { format: SNAPSHOT_FORMAT, input: PeriodInput { month, tax_period, items, rules, employees: vec![这一个人] } }`，`snapshot::encode` 成 `document_json`；`result_json` 是**从库里存的格拼出来的** `PayLineResult`（`amounts`：有数的格按项目编码；`texts`；`overrides`：`origin = override` 的项目编码；`net_cents`：实发那一格；`included`）——"不计发的人也一行"：各项为空、`included = false`。`appendix_json = "[]"`，`taken_at`、`taken_by` 是此刻的时间和操作人。逐人 `insert_pay_snapshot`，这时状态还是 `open`，触发器放行。`close_check` 第 4 条已经拦住过，所以不会有被跳过的人。
  4. **锁定**：`update_pay_period`：`status = closed`、`planned_pay_date = pay_date`（封账时填的计划发放日期，之后不再改，总纲 3.1.4）、`closed_at`、`closed_by`、`close_note`（去两头空白）。`rule_versions_json` 保持第 2 步写的那份，从此定稿。
  5. **记日志**：`close_period` / `pay_period` / 月份："封账 2027-01：共 N 人（计发 M 人）；计划发放日期 2027-01-10；封账说明：…"（说明为空就不写这一段）。N 是名单人数（含不计发的），M 是计发的人数。
- 封账之后：针对这个月份的写用例被 `ensure_editable` 拒绝，提示固定为"2027-01 已于 2027-01-08 封账，更正请在之后的月份做补发或补扣"；直接写库被触发器拒绝；没有任何办法解除封账。
- 返回 `CloseReport`：`member_count`、`included_count`、`totals` 取第 1 步算好的 `this_month`。`planned_pay_date` 和 `tax_period` 所在的月不一样时 `tax_period_matches_pay_date = false`，界面提示一句"税款所属期和发放日期不在同一个月，请核对"。

#### `correct_pay_date(month, actual) -> PayDateCorrection`

- 事务：一个。状态必须是**已封账**；编辑中的报"这个月份还没有封账，没有实际发放日期可以更正"（编辑中的月份不改计划发放日期，总纲 1.2 定了不做）。
- 步骤：
  1. `actual_pay_date = actual`；`tax_period` 按 `TaxPeriod::of(actual)` 重算并写回（总纲 3.6）。原来的税款所属期如果是使用者改过、不是按发放日期带出的，这一步会把它覆盖掉——界面确认框要写明。
  2. 往每一行快照的 `appendix_json` 末尾追加一条（`update_snapshot_appendix`）：`{ "kind": "pay_date_corrected", "at": 时间, "by": 操作人, "detail": { "from": 原日期, "to": 新日期, "tax_period_from": 原税款所属期, "tax_period_to": 新税款所属期 } }`。`document_json`、`result_json` 不动。
  3. 日志：`modify` / `pay_period` / 月份："更正 2026-12 的实际发放日期：从 2027-01-10 到 2027-01-12，税款所属期从 2027-01 到 2027-01"。
- **不重算、不改任何金额。** 税款所属期变了之后，编辑中的月份下一次重算会按新的归期装配累计（`pay_periods_in_tax_period` 读的是 `pay_period.tax_period`）。
- 返回 `PayDateCorrection`；`tax_period_changed` 时 `note` 写明"税款所属期从 ×× 变成 ××，归期变了会影响个税的累计，差额在之后的月份做不计税的补发或补扣处理"（二期方案 5.6）。新的税款所属期和另一个已封账月份相同时（两个已封账的月份落在同一期），`note` 里提醒一句；和某个编辑中的月份相同时也提醒一句（那个月份重算时按同期的几笔合并计算：它排在本月之后，本月就是它的"同期的前一笔"；它排在本月之前，它封账时会因为没有前一笔而自己认领月份，和本月重复算一个月的减除费用，差额只能在之后的月份补发或补扣）。服务层都不拦。

快照附录的条目统一成一个结构（`pay/view.rs`，`Serialize, Deserialize`），以后追加别的记录只多一个 `kind`：

```rust
pub struct AppendixEntry { pub kind: String, pub at: String, pub by: String, pub detail: BTreeMap<String, String> }
```

#### `replay_period(month) -> ReplayReport`

- 只读：取月份；没有快照（没封账）→ `AppError::Message`"YYYY-MM 还没有封账，没有快照可以复算"。
- 对每一行快照：`result_json` 解码成 `PayLineResult`；`snapshot::replay(&document_json, &stored)`（总纲 3.3）——它把 `document_json` 解码后交给和算薪**同一个** `calculate`，结果和存的逐项比。`matched` → 一致的人数加一；不一致 → 每一处金额差异是一条 `ReplayMismatch { employee_no, name, item_label, stored_cents, replayed_cents }`（总纲 3.6，修订版：带工号、姓名和项目的**名称**——名称取快照里当时的 `items`，界面不用拿编码去对名称）；"计不计发不一样、改过的 R 不一样、备注的文字不一样"表达不成金额差异的，和解码失败、格式版本认不出这类 `Err` 一样，只计入不一致的人数，原因写进 `notes`（"某（工号）：整行解码失败：…"）。`rows` 是快照的行数，`matched + 不一致的人数 == rows`。
- 日志（之后一个小事务）：`replay` / `pay_snapshot` / 月份："复算 2026-12：N 人全部一致" / "复算 2026-12：N 人里有 M 人不一致"。
- 复算不查库里的主数据（薪酬标准、扣除记录以后怎么改都不影响），只用快照——这就是"快照每一行自包含"（总纲 1.5 第 7 条）的意义；测试要盯住"把一条薪酬标准改掉之后复算仍然一致"。

### 4.9 批量导入（`pay/standards_import.rs`、`pay/tax_import.rs`、`pay/sheet_import.rs`，WP18、WP19）

**共同的做法**（照一期导入，`crates/hr-app/src/import/mod.rs:192-251`）：`preview_*` 在锁外读文件（复用 `crates/hr-app/src/import/read.rs:119-177` 的 `scan` / `read_sheet`，`.xls` 和 `.xlsx` 都能读；`.xls` 取表按 `sheet_names()` 的顺序，`AGENTS.md` 第 10 节），在 `self.read` 里对着库校验，不写；`apply_*` 在 `guarded_transaction(backup::PREFIX_BEFORE_IMPORT, ..)` 里**再校验一遍**（保证写进去的就是预览里看到的），有错误的行就什么都不做（备份都不做——先只读地校验，同一期 `import/mod.rs:203-207`），然后写入、留痕、记日志。原始值的留痕复用一期的 `import_batch` / `import_row`（`001_init.sql:271-290`），`sheet` 一栏写导入的种类。

**文件格式**（第一张工作表，表头在第 1 行，按表头文字找列，列的顺序不限；扣缴端导出、导入的真实格式等经办人给样例——总纲问题 24）：

| 导入 | 列 | 一行是什么 | 预览怎么分类 |
|---|---|---|---|
| 薪酬标准 | 工号、姓名、发法、金额（元）、生效月份（`YYYY-MM`）、备注（可空） | 某人自某月起的一段（发法认"年薪制""固定月金额"） | 新增（这个人在这个生效月份没有没作废的一段）/ 修改（有：覆盖发法、金额、说明）/ 跳过（和已有的一样）/ 错误（工号找不到、金额不是数字或为负、发法认不出、生效月份认不出；在中间插一段造成重叠也是错误） |
| 扣除记录 | 工号、姓名、扣除项目、每月金额（元）、起始（税款所属期 `YYYY-MM`）、结束（可空）、备注 | 某人某一种扣除的一段 | 新增 / 修改（同人同项目同起始：覆盖金额、截止、说明）/ 跳过 / 错误（工号找不到、项目不在字典里、金额不是数字或为负、起始晚于结束、和已有的段重叠） |
| 扣缴端税额 | 工号、姓名、本期税额（元） | 某人这一期的税额 | 可写入（`rows`）/ 工号重复（`duplicate_numbers`，取第一次出现的）/ 姓名和工号不一致（`name_mismatches`，以工号为准，只提醒）/ 工号不在名单里或本月不计发（`unmatched`，提醒并跳过，**不算错误**）/ 税额不是数字或为负（`bad_amounts`，错误——只有这一类让 `has_errors = true`） |
| 工资表模板 | 现行表格式的文件：按表头文字认出考勤扣款、驻村补贴、七项代扣、备注几列，其余列（年度薪酬、公式列）忽略 | 一个人的手工列 | 和粘贴同一个格式（`EntryEditPreview`），备注那一列是文字项，也进 `changes`（带着 `text`）；按**姓名**认人（现行表没有工号列，二期方案 2.2）：同名多人或找不到的行是错误 |

- 导入薪酬标准、扣除记录时每一行走和手工保存相同的规则（4.3、4.4 的衔接、不重叠、字典检查）——把那里的校验和写入写成 `_in` 主体，导入和手工保存共用。
- 扣缴端税额的导入里，工号对不上名单的行（不在名单里、`active = 0`、本月不计发）**只是提醒并跳过**：扣缴端导出的文件里常有这个月没发工资的人，不是文件的错；只有税额不是数字或是负数的行才是错误（`has_errors`）。`apply_agent_tax_import` 只写 `rows`，走的是 `set_agent_tax_in` 的主体（`source = imported`），所以同样只接受这一期的最后一笔（4.7 节）；日志照总纲 3.6 `set_agent_tax` 那一行记（`tax_check` / `pay_period` / 月份）："录入 2027-01 的扣缴端税额：a 人（从文件 ××.xlsx 导入；跳过 b 人：不在名单里或本月不计发）"。
- 工资表模板里"代扣医疗"那一列是合并数（大病医疗并入医疗）：导入时写进"代扣医疗基本险"，"大病医疗（固定金额）"那一项**不动**，预览里提醒一句"这一列是合并数，大病医疗那一项保持原来的数"。施工时若发现和现行表对不上再调（第八节）。
- `preview_sheet_import` 的预览里 `changes` 是校验之后要去写的那一份，界面确认后**原样**交给 `set_entries(month, changes, EntrySource::Imported)`，不用自己从 `cells` 拼回去（总纲 3.6，修订版；0.2 第 2、11 条）。
- 导入薪酬标准、扣除记录的日志：`import`，对象是对应的表（`salary_standard`、`tax_deduction`），编号写导入批次的编号（一期导入的日志用批次号，`crates/hr-app/src/import/mod.rs:227-241`）；摘要"导入薪酬标准：新增 a 条、修改 b 条、跳过 c 条；文件 ××.xlsx；导入前的数据备份在 …"。导入扣缴端税额的日志见上一条（它改的是名单行上的核对数，照 `set_agent_tax` 记）。

**写工作簿的两个公开函数**（总纲 3.6，修订版加；不在 `impl HrService` 里，不碰库、不记日志，只给界面测试当夹具用——行类型见 3.6 节，数据由调用方给，测试里全是编造的）：

```rust
// pay/standards_import.rs
pub fn write_standards_workbook(path: &Path, rows: &[StandardsImportRow]) -> Result<(), AppError>;
// pay/tax_import.rs
pub fn write_agent_tax_workbook(path: &Path, rows: &[AgentTaxImportRow]) -> Result<(), AppError>;
```

- 两个都写 `.xlsx`（`rust_xlsxwriter`），第一张工作表、表头在第 1 行，列和上表"文件格式"一栏一样（薪酬标准：工号、姓名、发法、金额、生效月份、备注；扣缴端税额：工号、姓名、本期税额）。发法写成"年薪制""固定月金额"，金额用 `money::cents_to_yuan` 写成两位小数的数值单元格，年月写成 `YYYY-MM` 的文本格。
- 做法同一期的 `hr_app::sample::write_roster_workbook`（`crates/hr-app/src/sample.rs:1684`）；写文件失败时提示同一期导出（`delivery.md` 1.5 的两句）。
- 验收：写出的文件能被对应的 `preview_*_import` 读回（总纲 WP18、WP19）；读不回来就是这两个函数和读的那一边有一边写错了格式，改哪一边由测试指出。

### 4.10 导出（`pay/export.rs`、`pay/slips.rs`，WP37、WP38）

#### `export_payroll(month, path, reveal_sensitive) -> PayrollExport`

- 前提：这个月计算过（`calculated_at` 有值），否则"还没计算过，没有可导出的数"。编辑中、已封账的月份都能导出（只读）。
- 取数和页面同一套（`payroll_view_in`），保证"导出的工作表用 Excel 打开，每一格和页面一致"。
- 第 1 张表（工作表的名字施工时按现行表定，"未核实"）：表头在**第 1 行**，没有标题行（一期的 `write_workbook` 固定先写标题行，这里另写一个不带标题行的小函数，总纲 2.8）；23 列按 `export_column` 的字母排，A 列是序号（导出时生成 1…n），B～W 的列头文字取 `pay_item.export_header`、**空着用 `pay_item.name`**（总纲 3.1.1，修订版）；两个项目并成一列的（"大病医疗（固定金额）"并入"代扣医疗基本险"那一列，两格之和），表头由排在前的那个项目提供——预置时 `export_header` 都是空的，O 列现行表的原文拿到后由使用者把 `social_medical` 的 `export_header` 改成原文（改数据，总纲 1.6 第 8 条）；预置的文字和现行表头是否逐字一致未核实（总纲 1.6 第 1 条）。只写**计发的、名单口径是年薪制**的人；金额是数值单元格（`money::cents_to_yuan`，格式 `#,##0.00`）；身份证号默认掩码，`reveal_sensitive` 为真写完整值；冻结表头。
- 第 2 张表"内退（待岗）人员发放表"：**计发的、名单口径是固定月金额**的人——工号、姓名、部门、生活费（固定发放额）、七项代扣、代扣个人所得税、实发工资；没有这样的人时不出这张表。
- 写完文件后一个小事务记日志：`export` / `pay_period` / 月份："导出 2027-01 工资表：在岗 a 人、内退（待岗）b 人"；`reveal_sensitive` 为真时加"，含敏感信息的完整值"（同一期名册导出，`rosters.rs:222-232`）。
- 写 Excel 的样式沿用一期 `crates/hr-app/src/rosters.rs:260-287` 的做法；那里用到的 `Styles` 等几个私有项由 WP33 做了顺手改成 `pub(crate)`、WP33 跳过时由 WP37 改（总纲 2.8）。文件扩展名沿用 `with_extension`（`:248-257`）。返回 `PayrollExport`。

#### `export_pay_slips(month, path) -> usize`

"一人一段"：每个人一小段——两行小标题（姓名、工号、部门、月份），下面一张"项目 | 金额"的竖表，只列这个人有数的项目；只写计发的人；版式细节等使用者看过样子再调（总纲 WP38；`delivery.md` 1.4 有建议的默认样子）。日志 `export` / `pay_period`："导出 2027-01 工资条：N 人"（计发的人数）。返回人数。

#### `export_file_names(month) -> ExportFileNames`

只读（总纲 3.6，修订版加）。给"另存为"对话框的建议文件名，**不含扩展名**，规则照 `delivery.md` 1.6、写在代码里不新增参数：

- `payroll`：`{公司简称}工资表{工资月份}`，`pay_slips`：`{公司简称}工资条{工资月份}`；工资月份写成 `YYYYMM`（例：`示例工资表202611`、`示例工资条202611`）——用工资月份而不是导出日期，同一个月导出几次文件名一样，按名字排序就是按月份排序。
- 公司简称取系统参数 `company.name`（`crates/hr-domain/src/params.rs:54-63`，标签"公司简称"；一期名册文件名里的 `{short}` 用的也是它，`crates/hr-domain/src/roster.rs:780-790`），没设置时留空。
- 取不到月份报"还没有建立 YYYY-MM 的工资表"。不写库、不记日志。界面上预填进"另存为"对话框，使用者可以改；起始目录沿用一期（"我的文档"，没有就用数据目录，`delivery.md` 1.6）。

### 4.11 交给界面的"二次确认"信号

服务层不弹框。它用四种办法告诉界面"这一步要先确认"：

1. **必填的原因参数**：`void_period`、`void_salary_standard`、`void_tax_deduction`、`void_pay_rule`、`void_adjustment`、`remove_member` 的 `reason`，`set_included(false)` 的 `reason`，`save_adjustment` / `save_adjustments` 的原因字段——服务层拒绝空原因（"…要填写原因，原因会记进操作日志"）。界面用一期的 `ReasonForm`（`crates/hr-ui/src/support.rs:356`；撤销类用 `calm`，`:376`）。
2. **动手之前就能取到的"影响范围"**：封账用 `close_check`（名单人数、计发人数、本月和上个月并排的各项合计、变化大的项目、拦住的原因——红色确认框用 `support::confirm`（`:117`）和 `impact_block`（`:158`）列出来）；粘贴、导入用各自的预览；重新取名单用 `refresh_members` 返回的 `MemberRefresh`；改 R 用 `tax_check` 的差异行；移出名单、多人登记补差都是界面上先选人再确认。
3. **返回 `AppError::Issues`**：`close_period` 被拦住时每条原因的 `field` 是 `"close"`，界面逐条显示、不放行；`set_entries` 整批被拒时 `field` 是 `"cells"`；`save_adjustments` 有一人不过时每条的 `field` 是那个人的工号，界面标到那个人上。
4. **返回值里的标志**：`PayDateCorrection.tax_period_changed`、`CloseReport.tax_period_matches_pay_date`、`PayrollExport.reveal_sensitive`、`EntryEditReport.rounded_cells`。

逐个用例要不要确认见 4.0 的表；确认框的样子、按钮颜色在 `ui.md`。

### 4.12 历史对账工具用到的服务层做法（WP40）

按总纲 WP40（修订版重写）：`examples/reconcile.rs` 一次运行吃**多份**历史工资表（`<历史工资表>=<工资月份>`，按月份从早到晚），在**同一个临时库**里先建第 1 个月、封账，再建第 2 个月——个税的累计才带得过去（原来"一个月一个临时库"的写法，第二个月的 R 只能报"个税断链"）。它只调公开的用例，不碰任何真实数据；命令行的具体写法、报告格式、通过标准在 `delivery.md` 5.2。

- **临时库**：`HrService::open_with(OpenOptions::new(输出目录下的一个子目录, 固定时间), "对账")`（同一期测试的写法），整个运行只用这一个库；输出目录由命令行给（仓库外）。
- **三个可选输入**（总纲 WP40；命令行和文件格式由交付分册定，`delivery.md` 5.2.2）：`--deductions` ① 扣除与期初数的表——R 列要靠它；`--name-map` ② 姓名–工号对照表——现行表没有工号（二期方案 2.2）；`--agent-tax` ③ 扣缴申报表（每人每期的"应预扣预缴税额"）——有它时 R 列改和它比，不和带着断链的原列比（默认口径问题 8、27）。文件格式：①② **已由交付分册定了**（都是 `.xlsx`，列名以第 1 行的表头为准、顺序不限，金额写元）——① 两张工作表：`扣除记录`（工号、姓名、扣除项目、每月金额、起始月、截止月）和 `期初累计数`（工号、姓名、截至月份、累计收入、累计专项扣除、累计专项附加扣除和其他扣除、累计已预扣税额、任职受雇月份数），扣除项目写系统字典「扣除项目」里的名称，对不上的行报错停下；② 任何一张有"工号""姓名"两列的工作表，一期的在职名册导出就能用。只有 ③ 的列名**未核实**（没有样例，第九节）：施工时按拿到的样例定"姓名""证件号码""应预扣预缴税额"三列的表头文字，定不下来就先不支持 `--agent-tax`——带了它时报"还不认得这个文件的格式"并停下。工具只照这些格式读，本分册不另定一套。
- **每个月的步骤**（都走正式的用例，口径只有一份）：
  1. 认人：有对照表时按它把姓名换成工号；没有时按姓名登记人，工号由工具按行序编一个（只在临时库里用，技术上的默认做法）；重名又没有对照表 → 报错停下（总纲 WP40）。
  2. 没登记过的人用一期的 `save_employee` 登记（身份证号留空或写 `***`），`save_salary_standard` 登记年度薪酬（历史表的 E 列；一个人中途变过标准的，按月份登记几段）。
  3. 第 1 个月先录入参数和个税资料：`save_pay_rule` 填进参数确认表里的值（`delivery.md` 5.2.1 第 4 条，含发薪规则），`save_tax_deduction`、`save_tax_openings` 录入输入 ①。没有输入 ① 时这两步跳过，R 列报"个税断链"。
  4. `next_period_defaults` 带出计划发放日期和税款所属期（按填进去的发薪规则）→ `create_period`。税款所属期要和当时申报的一致——由使用者保证参数确认表里的发薪规则是对的。
  5. `set_entries` 录入手工列（H、I、K～P、W；考勤扣款按现行表的正负号约定，`delivery.md` 1.2.2）→ `calculate_payroll` → `payroll(month)` 逐人逐项和历史表比。
  6. 封账，下个月的累计才带得过去：实发为负的行先 `set_negative_note(month, 员工, "对账：历史表的实发为负")`；`close_period(month, 计划发放日期, "对账：历史工资表没有扣缴端税额")`——说明非空，"没有扣缴端税额"那一条不拦（4.8 节第 6 条）。
- **比较**：F～Q、S～V 逐人格比；R 列有输入 ③ 时和"应预扣预缴税额"比，没有输入 ① 时只能报"个税断链"（其余列照常比），报告首页写明缺了哪些输入。原因分类（取整 / 驻村补贴没加进应发 / 个税断链 / 补差 / 其他）和报告格式（汇总、差异明细、逐人逐项、没对上的人四张表）照 `delivery.md` 5.2。
- **服务层不为它另做用例**：用的都是第四节的公开用例和一期的 `save_employee`。`tests/pay_reconcile.rs` 用编造的样例文件走一遍流程（总纲 WP40 的验收：单个月份逐人一致；连续两个月、第二个月的 R 和历史一致——带了输入 ①；缺输入 ① 时 R 列报"个税断链"、其余列照常比；重名又没有对照表时报错停下；example 能编译）。
- 真实的对账由使用者拿脱敏副本在仓库外执行，结果不进代码库（红线 1）。

## 五、和一期的衔接

### 5.1 工资表的名单怎样从员工档案和状态变动取数

不是"把花名册导进工资表"（二期方案 6.3）。新建月份和"重新取名单"时，服务层按一条规则从一期的员工主数据算出名单，存进 `pay_member`：

> 一个没作废的员工进工资月份 M 的名单，当且仅当 M 里**至少有一天** d，他在这天在职（一期的 `employment::employed_on`，`crates/hr-domain/src/employment.rs:15-30`；离开当天不算在职，`:55-66`），而且他这天的「在岗状态」的工资口径不是"不进工资表"。

各状态按默认口径（默认口径问题 13；挂在「在岗状态」字典取值上的属性 `ItemAttrs.pay` 可以改，改了按字典来）：

| 这一天的「在岗状态」 | 工资口径（默认） | 进不进名单 | 名单口径 `pay_method` |
|---|---|---|---|
| 在岗 | 年薪制 | 进 | `annual` |
| 待岗 | 固定月金额 | 进 | `monthly` |
| 内退 | 固定月金额 | 进（内退开始日期之前在岗的日子同样算） | `monthly` |
| 未正式入职、离职、退休 | 不进工资表 | 不进 | — |

这条规则自然得出几个要点：

- **离职当月进、折算**：离职之前的那几天他的状态还是"在岗"，所以进当月的名单；在职起止日算到离开的前一天，`calculate` 按天折算（二期方案 6.4"月中离职、退休：当月进工资表、按天折算"）。退休同理（办理退休之前的在职日子）。
- **退休、未入职不进**：退休之后、入职之前没有任何一天在职，规则自动排除；退休返聘、劳务派遣、非全日制的人档案上是什么状态就按什么状态来，第 1 步不另做（默认口径 13）。
- **待岗、内退的人算在职**：他们没有离职记录，`employed_on` 一直是真；口径来自状态。内退的人社保个人部分从生活费里扣，第 1 步就是他们名单里的手工项照录（二期第 2 步接上缴费基数后改成自动算）。
- **月中办内退的那个月**：薪酬标准的生效月份一律是某月的 1 日（二期方案 5.3），办内退自动生成的那一段从内退开始日期所在的月起生效、整月按固定月金额算（5.4 节）——前半月按年薪算、后半月按生活费算，第 1 步不做（第八节）。
- **入职、复职月中生效的人**：入职状态变动登记之后，点"重新取名单"才进名单（名单不会自己变，二期方案 6.3 第 4 条）。

**取名单的算法**（`pay/periods.rs` 的私有函数 `roster_for(conn, ctx, month)`，`create_period` 和 `refresh_members` 共用）：

```rust
pub(crate) struct RosterEntry { pub employee_id: EmployeeId, pub pay_method: PayMethod, pub department_id: Option<DepartmentId> }

/// 按上面的规则算出某个月该进名单的人，按部门的排序值、再按工号排。
fn roster_for(conn: &Connection, ctx: &Context, month: PayMonth) -> Result<Vec<RosterEntry>, AppError>;
```

1. 取没作废的员工（`repo::employee::employees`，默认不含作废的，`crates/hr-storage/src/repo/employee.rs:77-78`）。每个人建一个 `Timeline`（3.2 节）。
2. 从月初到月末逐天问 `in_service`：一天都不在职的不进。
3. 在职的日子里找状态口径不是"不进"的（口径取法：字典取值上挂了 `ItemAttrs.pay` 就用它，没有就 `pay_model::default_policy(编码)`——老库里「在岗状态」的取值没有这个属性，按编码兜底，同一期名册口径的写法 `crates/hr-domain/src/roster.rs:60-95`）。一天都没有的不进。
4. 名单口径：这个人本月生效的那一段薪酬标准的发法（`effective_segment`）；没有一段时按上面那些日子里**最后一天**的状态的口径（离职当月的人那天还是"在岗"，所以是年薪制）。
5. 月末部门：这个月最后一天所在的部门——最后一条生效日期不晚于月末、带编号快照的变动之后的部门（`after_ref.department_id`），没有这样的变动就是档案上现在的部门。上报时和名册对得上（二期方案 6.4"部门调整"）。
6. 按部门的排序值、再按工号排好返回。

状态在月中间变过的人（月中入职、离职、内退、待岗、复岗）都靠 `Timeline` 重放变动履历得到"那天的状态"（3.2 节）。履历只记名称、不带编号快照的（升级前登记的，或示例数据里的"入职""职务调整"），状态用名称反查编码；实在认不出的按档案上现在的状态算。

### 5.2 "本月是否计发"的默认规则、手工加入

- **默认全是"计发"**：按规则带进名单的人 `included = 1`、没有原因。没有任何状态会自动把开关关掉——规则已经把不该发的人挡在名单外面了。
- **关掉是手工动作**：`set_included(…, false, 原因, 说明)`，原因必选（「不计发原因」字典，预置五条，待问题 23 列全），记日志，**不改档案里的状态**（借调、停薪留职、长期病假、入职当月缓发的人档案上还是原状态）。关掉的人整行变灰、各项为空、不进合计、不导出。
- **手工加入**：档案里有、规则没带出来的人（借调回来了、退休当月单位另发补贴的）用 `add_member` 加进**编辑中**的月份，`joined_by = manual`，记日志。手工加入的人之后"重新取名单"不会被移出（规则里又没有他的话）；要移出用 `remove_member`，要原因、记日志（4.1 节）。
- **重新取名单保留已关掉的开关**；不再符合条件的人只是置成"不在名单里"，手工项留着（4.1 节）。已封账的月份不能重取（`ensure_editable`）。
- **差异核对**：`member_diff` 列出"在职名册里有、这个月没计发"和"计发了、不在在职名册"两份，每一处都带解释，解释不了的单独列出（档案的状态或日期有问题）。

### 5.3 复职人员沿用累计

复职沿用原工号和原档案（`crates/hr-app/src/status.rs:295-304`：改"进入本公司时间"，初次入职日期不动），员工编号不变。于是个税这边的三样东西都自然接上，不需要任何特殊处理：期初累计数按员工编号存（`tax_opening` 的 `UNIQUE (employee_id, tax_year)`）；以前各月按员工编号找得到（`pay_member.employee_id`、快照的 `employee_id`）；任职受雇月份数按"在名单里的已封账税款所属期"数（一期只算一个月），离开的那几个月不在名单里就不算（3.4 节）。复职当月按天折算（`Timeline` 的复职日期来自 `rehire_dates`，`crates/hr-storage/src/repo/records.rs:565-583`）。答复"复职后累计重新起算"时只改 3.4 节第 2～4 步（默认口径问题 15 的"改模块"）。

### 5.4 办内退时自动生成薪酬标准：对一期代码的改动（WP33，条件包）

> **2026-12-26 已做完**（使用者答复"内退由公司发"）。和下面的设计有三处出入：`from_early_retirement_in` 的第二个参数是带时间的 `actor: &Actor`（演示数据要求时间由调用方传），生成的日志在衔接发生时追加"，原来的一段截止到 ××"；导入内退名册时税前数为空的行不生成薪酬标准（和 `save_early_retirement` 的"新增且税前有值"一致），校验阶段的预查只在内存里模拟（`early_retirement_overlap`）；`latest_closed_net_in` 在这个人最近一期快照里不计发（或算不出来）时继续往前找。`import/normalize.rs` 核实后不用改。记录在 `acceptance.md` 第 12 节。

只在问题 13 答复"内退由系统发"时做。目的（二期方案 6.5）：内退生活费只留一处维护——办内退时用内退信息表的税前数生成一条"固定月金额"的薪酬标准，之后调生活费只改薪酬标准；内退信息表的两个金额列在数据上不变，只是不再参与计算。

**公共主体**（新写在 `pay/standards.rs`，`records.rs`、`status.rs`、`import/` 都调它）：

```rust
/// 用内退信息表的税前数生成一条"固定月金额"的薪酬标准（生效月份是内退开始日期所在的月），
/// 并把这个人生效月份最晚的那一段截止到它的上一个月（和 save_salary_standard 的衔接规则同一段代码）。
pub(crate) fn from_early_retirement_in(tx: &Transaction<'_>, ctx: &Context, operator: &str,
    employee: EmployeeId, start_date: Date, amount_before_tax_cents: i64) -> Result<SalaryStandardId, AppError>;
```

生成的记录：`method = monthly`、`effective_from = YearMonth::of(start_date)`、`effective_to = None`、`amount_cents = 税前数`、`source = early_retirement`、`note = "办内退时由内退信息表的税前数生成"`；衔接不上（重叠）时报错，调用方的事务整个撤销。日志 `register` / `salary_standard` / 记录编号："办内退时生成 某某（工号）的薪酬标准：自 2024-06 起按固定月金额"。

**改动的五处：**

| 文件 | 现在 | 改成 |
|---|---|---|
| `crates/hr-app/src/status.rs:224-236`（`apply_status_change` 里 `StatusExtra::EarlyRetire` 的校验） | 两个金额只查不为负，可以都不填 | 税前生活费必填：`None` 记错误"办内退要填税前生活费，系统按它生成薪酬标准"；税后可以不填 |
| 同文件 `:375-389`（事务里写内退记录的地方） | 只写 `early_retirement` | 写完内退记录后接着调 `from_early_retirement_in(tx, ctx, &self.operator, id, effective_date, 税前数)`；操作日志的摘要末尾加"；已生成自 YYYY-MM 起的薪酬标准" |
| 同文件 `:576-584`（`undo_change` 撤销内退） | 只作废现行一段的内退记录 | 再作废这个人 `source = early_retirement`、`effective_from` 等于这次内退生效月份的那一段薪酬标准（原因写"撤销内退变动"）；被它截止掉的前一段，截止月份正好是这个月的上一个月、而且这个人后面没有别的段时，恢复成一直有效，否则不动并在撤销的日志摘要里加一句"原薪酬标准仍截止在 ×× 月，请到薪酬标准里检查" |
| `crates/hr-app/src/records.rs:441-468`（`save_early_retirement`，补录、更正用） | 只写内退记录 | **新增**且税前数有值时同样调 `from_early_retirement_in`；修改时不碰薪酬标准（两个金额列是"办内退时的标准"，调生活费去薪酬标准页） |
| `crates/hr-app/src/import/validate.rs:874-875`、`import/write.rs`（导入内退名册） | 两个金额原样写进内退信息表 | 校验阶段预查"生成之后会不会重叠"（重叠算这一行的错误）；写入阶段写完内退记录后调 `from_early_retirement_in`。`crates/hr-app/tests/service.rs:1899-1900` 断言的两个金额照旧成立（内退信息表的数据不变） |

总纲 4.2 把 `import/normalize.rs` 也列在 WP33 里；按本分册的做法它不用改（内退名册的列不变），施工时以实际为准。

**内退名册的两个金额**（同一工作包）：`crates/hr-domain/src/roster.rs:732-739` 现在读内退信息表的两个金额；改成从外面传——`RosterPerson` 加两个字段 `early_retirement_amount_cents`（现行薪酬标准的每月金额）和 `early_retirement_net_cents`（最近一期已封账工资表里算出来的实发），`:1345` 起的内退名册测试改成从外面传数。`crates/hr-app/src/rosters.rs:116-198` 的 `roster()` 给这两个字段取数，用两个只读的小函数：

```rust
// pay/standards.rs
/// 截止日所在的月生效的那一段薪酬标准的金额（固定月金额）。
pub(crate) fn standard_amount_on(conn: &Connection, employee: EmployeeId, month: PayMonth) -> Result<Option<i64>, AppError>;
// pay/closing.rs
/// 不晚于 `upto` 的最近一期已封账工资表里，这个人计发时的实发；没有就是 None。
pub(crate) fn latest_closed_net_in(conn: &Connection, employee: EmployeeId, upto: PayMonth) -> Result<Option<i64>, AppError>;
```

第二个读的是那个月快照的 `result_json`（已封账月份以快照为准），不看 `pay_entry`。答复"内退照旧在系统外发"时跳过整个 WP33 和 WP34，只做 WP35：把内退的工资口径在字典里设成"不进工资表"，名单规则就自动把内退的人排除（5.1 节的口径来自字典属性）。

## 六、演示数据（WP39）

本节只写**怎么写进库**；加哪些人、每个人的数是多少，以 `delivery.md` 第三章（3.3～3.8）为准——那一册是演示数据的清单，这里不另编一套数（本分册第一轮写的"例如 10 日发、R3 一档 120,000.00、内退每月 3,200.00 和 2,800.00"是起草时的例子，作废）。

### 6.1 加什么（全部编造）

按总纲 WP39"做完的样子"，`sample` 模块多出这几块：

| 加什么 | 做法 |
|---|---|
| 人员 | `delivery.md` 3.3 新加的三个示例员工（待岗、本月离职、月中入职各一位）；补缺只加工号不在库里的人，使用者自己的档案不动 |
| 薪酬标准 | 按 `delivery.md` 3.4 的职级表：在岗的按年薪制，内退、待岗的按固定月金额（内退那两段来源写 `early_retirement`，由示例数据直接写）；退休、离职、已作废的人不给（不进工资表）。新建示例库时顺手把两位内退的示例员工的内退记录税前数填上（现在是空的，`crates/hr-app/src/sample.rs:1639-1640`），补缺时不改已有的内退记录 |
| 扣除记录 | 按 `delivery.md` 3.5：起止月份是税款所属期，"年初"指已封账那个月的税款所属期所在的纳税年度的 1 月；其中一条的起始月落在已封账那个月的税款所属期（演示"追溯提示"和"按累计数补扣回来"） |
| 期初累计数 | 按 `delivery.md` 3.5 的推法：给"已封账那个月的税款所属期"的上一期；那一期正好是纳税年度第一期（1 月）时不写（累计全零）。测试的固定时间线下已封账月份的税款所属期是 12 月，所以要写 |
| 规则参数 | `pay_rule::RULES` 每个有参考值的键写一版（`pay_rule::default_value`，生效月份照 `delivery.md` 3.6）；发薪日两个键没有参考值，演示用"每月 15 日发上个月的工资"（`delivery.md` 3.2），说明写"示例数据" |
| 两个月的工资表 | **月份从 `at` 推出**（`delivery.md` 3.1；总纲 WP39 写死）：已封账的 = `at` 所在月的上一个月，编辑中的 = `at` 所在月，不设常量。已封账的那个月（`delivery.md` 3.7）：取名单 → 录手工项 → 计算 → 录入扣缴端税额（等于系统数）→ 封账（带快照）。编辑中的那个月（`delivery.md` 3.8）：取名单 → 录手工项 → 关一处计发（借调）→ 登记一笔一次性发放（并入当月）和一笔不计税的补发（退票重发）→ 计算 → 录入扣缴端税额 → 按扣缴端的数改一个人的 R；里面留着**一处实发为负**（待岗的人代扣比生活费大）、**一处不计发**、**一笔一次性发放**、**一笔补发**、**一处改过的 R**。实发为负没处理，直接点封账会被拦住，正好留给封账演练 |

### 6.2 怎么加：走和服务层一模一样的路径

演示库里的工资数据**不用仓储函数硬写**，而是调 3.1 节的 `_in` 主体——这样快照是真正的封账代码写出来的、日志和真实操作一样、规则也都被校验过一遍（总纲 WP39 采纳了这个做法）。做法：`sample` 模块加一个私有函数（`sample.rs` 已经 1,900 多行，可以拆到 `crates/hr-app/src/sample/pay.rs`，在 `sample.rs` 里 `mod pay;`——总纲 4.2 允许 WP39 新增这个文件）：

```rust
/// 演示用的工资数据。在调用方的事务里；`only_missing` 为真时只补库里没有的（幂等）。
fn pay_demo_in(tx: &Transaction<'_>, at: &str, by: &str, only_missing: bool) -> Result<PayDemoTopUp, StorageError>;
```

- **月份**：`at` 的前 10 个字符是日期，`hr_domain::dates::parse_day` 解析（`crates/hr-domain/src/dates.rs:176`）后 `PayMonth::of` 得到编辑中的月份，它的上一个月是已封账的月份（`PayMonth::previous()`，总纲 3.2）。`at` 在测试里是 `with_sample` 的固定时间戳 `"2026-12-01 09:00:00"`（`crates/hr-app/src/service.rs:436`，**这一行不要改**，总纲 2.8），所以测试库永远是"2026-11 已封账、2026-12 编辑中"，期望值可以写死（`delivery.md` 3.9）；补缺时是当时的时间，演示库永远是"上个月已封账、本月编辑中"。
- **时间**：`calculated_at`、`closed_at`、每一条日志的时间都取传进来的 `at`，不读时钟（总纲 WP39 的验收）。
- 在 `fill`（`crates/hr-app/src/sample.rs:1261-1677`）的事务里、参数写完之后调用。它按顺序：写规则（幂等，见 6.3 第 4 步 b）→ 写薪酬标准、扣除记录、期初累计数 → `Context::load(tx)` → `create_period_in(上月)` → `set_entries_in(手工项)` → 计算 → `set_agent_tax_in` → 封账(上月) → `create_period_in(本月)` → `set_entries_in(手工项)` → `set_included_in(不计发)` → `save_adjustment_in(一次性发放)`、`save_adjustment_in(补发)` → 计算 → `set_agent_tax_in` → `apply_agent_tax_in(一个人)`。`_in` 主体返回的是 `AppError`，这里折成 `StorageError`（存储错误原样取出，其余变成 `StorageError::Invalid(文字)`），和 `fill` 的返回类型接上。
- `fill` 返回的 `TopUp`（`sample.rs:1082-1087`）加一个字段 `payroll: Vec<String>`（补了哪几个月的工资表）——月份是从 `at` 推出来的运行时的文字，不是 `&'static str`；跳过工资表时原因在结果里说明（6.3 第 4 步 d）。`crates/hr-app/examples/sample_db.rs:27-33` 的打印跟着加一行。

新建库（`with_sample` → `populate` → `fill`）和补缺（`top_up` → `fill`）都经过这一个函数；`service.rs` 不用改，`crates/hr-app/tests/service.rs:2613-2630` 那条"第二次补缺不再记日志"的断言不变（总纲 8.1 第 6 条写着它核对过 `:2630`；本分册没有再核这一处）。

### 6.3 给演示库"补缺"的步骤（**只写步骤，施工时不执行；执行的人是使用者**）

1. **前提**：问题 22（发薪日）、9（启用月）、13（内退是否由系统发）答复到了——它们决定演示的发薪规则、期初累计数、内退那两段怎么来；**不决定月份**，月份跟着 `at` 走（`delivery.md` 3.1）。WP39 的 `tests/pay_sample.rs` 和三条全局命令通过。使用者看到的步骤（关程序、留底、运行命令）在 `delivery.md` 3.12，这里是程序里怎么做。
2. 使用者先关掉程序，自己把演示版的 `data` 文件夹复制一份留底（程序之外的人工动作）。
3. 使用者运行 `cargo run -p hr-app --example sample_db -- <演示版的 data 目录> --top-up`（`crates/hr-app/examples/sample_db.rs:21-35`）。开发者不碰 `target/release/演示版` 本身（总纲 WP39 的风险）。程序依次做：
   - 打开库：演示库的结构版本是 3，发现待执行的 004，先做一份 `pre-migrate-` 备份，再迁移（1.5 节）——十张空表出来了，旧数据一字不动；
   - `seed::top_up`：补三种字典、五种操作类型、工资项目（按编码补缺，已有的不动；`export_header` 预置时留空）；
   - `top_up_sample`：做一份 `before-import-` 备份（`crates/hr-app/src/service.rs:445-454`），再 `sample::top_up`：补缺示例员工（工号已在库里的人不动）→ 示例参数只在还没设置时填 → **补工资数据**（下一步）；
   - 补了人就记一条 `import` 日志。
4. 补工资数据的幂等规则（和补示例员工在**同一个事务**里，任何一步出错整个撤销，库和补之前一样）：
   - a. 读 `pay_period`：按 `at` 推出来的两个演示月份都已存在 → 工资数据什么都不补，返回。
   - b. 规则：对演示要用的每个键，`pay_rule` 里这个键一条未作废的都没有，才写参考值那一版；使用者已经设置过的（哪怕值不一样）一律不动——和 `sample_retirement_parameters`"只在还没设置时填上"同一做法（`crates/hr-app/src/sample.rs:1648-1656`）。
   - c. 薪酬标准、扣除记录、期初累计数：按工号找到库里的示例员工（刚补进来或原来就在的），这个人一条薪酬标准都没有才写演示的那一段；一条扣除记录都没有才写；期初累计数那一年没有任何一行才写。使用者自己登记过的不动。
   - d. 两个月份：库里一个演示月份都没有，**而且**库里最晚的月份（`last_pay_period`，含已作废）早于演示的已封账月份，才按 6.2 的顺序建；否则跳过工资表（前面几项照补），并在结果里说明"库里已经有 ×× 月的工资表，演示用的两个月没有补"。
5. 验证（使用者或开发者在**演示库的副本**上做，`HR_SYS_DATA_DIR` 指向副本）：再运行一次 `--top-up`，输出"补 0 人"、工资数据没有要补的、操作日志不增加；打开程序，工资表页有两个月，前一个月显示已封账、"复算核对"全部一致，后一个月编辑中，能看到实发为负的行、不计发的行、一笔补发和一个角上有记号的 R；`calculated_at`、`closed_at` 和日志的时间是补缺那天的 `at`，不是打开程序的时刻。
6. 出错时：到备份页用那份 `before-import-` 备份"恢复"（恢复之前程序会再做一份，`crates/hr-app/src/system.rs:289-315`）。
7. 示例数据一变，全部界面测试都要重跑（它们都用示例库，总纲 7.2）；金额、行数、行号都不写死，按姓名找行（`AGENTS.md` 第 10 节）；界面测试新建月份一律建"最后一个月的下一个月"，不要建"今天所在的月份"（`delivery.md` 3.1）。

## 七、测试清单

全部用临时数据目录（系统临时目录下带进程号的本项目专属目录，测完删掉，同一期 `crates/hr-storage/tests/storage.rs:22-48`、`crates/hr-app/tests/service.rs:18-50` 的写法）和编造数据（"测试甲"、不存在的地址码 `000000`）。每个用例一句"验证什么"。

### 7.1 存储层（`crates/hr-storage/tests/storage.rs`，WP2）

| 用例 | 验证什么 |
|---|---|
| `a_fresh_database_is_created_with_every_table`（改） | 新库一次升到 4，表名清单里多出十张新表 |
| `migration_003_gives_retired_people_their_own_status_and_refreshes_the_untouched_flow_table`（改） | 从 002 升上来执行了 `[3, 4]`（断言改，不删） |
| `migration_004_only_adds_tables_and_leaves_old_data_untouched` | 用 `MIGRATIONS[0..3]` 建一个 003 的库、写一行员工和一条日志；打开后 `migrated == [4]`、`pre-migrate-` 备份在、十张新表是空的、旧表的每一行和升级前逐字段相同 |
| `payroll_tables_round_trip_every_column` | 十张表各写一条（每个字段给非默认值，可空列分别试 NULL 和有值），读出来逐字段相等；`pay_item.export_header`（修订版加的列）默认空串、写了读回一样（总纲 WP2 的验收） |
| `payroll_unique_constraints_only_count_unvoided_rows` | `pay_rule`、`salary_standard`、`tax_deduction` 作废一条后同键可以再写；`pay_item` 的公式唯一只算启用的项目；`pay_period.month`、`pay_member`、`pay_entry`、`tax_opening`、`pay_snapshot` 的唯一约束 |
| `payroll_foreign_keys_reject_dangling_references` | 外键开着时引用不存在的员工、部门、月份、名单行、项目都被拒 |
| `negative_amounts_are_refused_by_the_database` | `salary_standard`、`tax_deduction` 的 CHECK（保留的话） |
| `a_closed_period_rejects_every_write_to_members_entries_and_adjustments` | 已封账月份上三张表的 `INSERT` / `UPDATE` / `DELETE`（含 UPSERT）都被拒，原因是 `PERIOD_LOCKED_MESSAGE`；编辑中的月份同样的语句都成功 |
| `a_voided_period_is_locked_as_well` | 已作废的月份同样写不进去 |
| `snapshots_can_neither_be_added_to_a_closed_period_nor_deleted` | 封账前能写快照；写入后 `UPDATE` 放行；`DELETE` 永远被拒；不能往已封账月份追加 |
| `an_adjustment_can_point_at_a_closed_origin_period` | 挂在编辑中月份、原月份已封账的补差能写 |
| `a_closed_period_cannot_be_reopened` | 已封账改回编辑中被拒；编辑中改成已封账放行（保留该触发器的话） |
| `the_lock_message_in_migration_004_matches_the_rust_constant` | `MIGRATIONS[3].1` 含有 `repo::pay::PERIOD_LOCKED_MESSAGE`（同一期盯着 003 的做法，`crates/hr-storage/src/migrate.rs:99-111`） |
| `merging_off_reasons_rewrites_only_open_periods` | 合并「不计发原因」的两个取值：编辑中月份的名单行改写了、已封账月份的没动、合并不报错 |
| `merging_deduction_kinds_rewrites_tax_deductions` | 合并「扣除项目」的两个取值改写 `tax_deduction.kind` |
| `pay_entries_of_a_period_come_in_one_query` | `pay_entries(period_id)` 返回这个月所有人的全部格，别的月份的不混进来 |
| `tax_differences_are_picked_by_origin_month_without_voided_ones` | `tax_differences_for_origins` 只取 `kind = tax_difference`、没作废、而且所在月份没作废的记录：补发、退票重发不混进来；作废的那笔、挂在已作废月份里的那笔都不返回；一次传几个原月份各归各的 |

### 7.2 服务层（`crates/hr-app/tests/pay_*.rs`，各服务包自己的）

**`pay_input.rs`（WP9）**

| 用例 | 验证什么 |
|---|---|
| `assemble_picks_each_rule_version_by_its_own_month_kind` | 1 月发放的 12 月工资表：工资规则取 12 月生效的那一版，个税参数取 1 月的那一版（二期方案 5.8 的那个测试） |
| `history_is_the_opening_plus_every_closed_month_after_it` | 期初累计数加之后两个已封账的税款所属期 → `history` 五项不多加、不少加；其他扣除里来自扣除记录的部分是按扣除记录起止月份算出来的应扣数（3.4 节第 4 步） |
| `history_starts_from_zero_in_the_first_tax_period_of_the_year` | 跨年：上一年 12 月税款所属期的月份不进本年的累计 |
| `a_sibling_in_the_same_tax_period_feeds_sibling_already_withheld_and_claims_month` | 同一税款所属期两份工资表：后一笔的 `sibling`、`already_withheld_cents`、`claims_month = false`，`months_employed` 多一个月 |
| `a_deduction_entered_after_closing_is_caught_up_from_its_start_month` | 3.4 节第 4、6 步（`delivery.md` 5.3 的 ⑥）：已封账月份的税款所属期 2027-01、编辑中月份 2027-02，封账之后登记一条起始月 2027-01、每月 2,000.00 的扣除 → 编辑中月份 `history` 的其他扣除多 2,000.00、本笔的 `extra_deduction_cents` 多 2,000.00；已封账月份的快照、存的格和 `replay` 都不变（端到端的 926.90 → 526.90 在 `payroll_flow.rs`） |
| `months_are_counted_per_tax_period_not_per_pay_month` | 同一税款所属期两份工资表都封账、某都计发 → 算下一期时 `history.months_employed` 是 1，加上本期认领的一个月是 2，不是 3 |
| `an_earlier_same_period_month_where_the_person_is_not_paid_still_claims_the_month` | 同期的前一笔里某在名单里但不计发 → 本期 `sibling` 是 `Some`（三项全 0）、`already_withheld_cents = 0`、`claims_month = false`、`history.months_employed` 多 1，**本笔的 `extra_deduction_cents` = 应扣月合计**（前一笔没有真的认领，这一期的扣除额一分不少）；前一笔自己的快照输入里 `tax` 是零；`calculate` 不报"没有认领本期的减除费用" |
| `a_sibling_payment_carries_the_deduction_it_actually_claimed` | 同期的前一笔计发、当时认领了 5,000.00，应扣没变 → 后一笔的 `extra_deduction_cents = 0`，`sibling` 的其他扣除里带着那 5,000.00（加手工的"其他扣除"项）；两笔认领的合计等于应扣月合计 |
| `a_deduction_starting_in_a_partly_closed_tax_period_is_claimed_by_the_open_payment` | 同期的前一笔封账之后才登记、起始月落在本期的扣除 → 后一笔的 `extra_deduction_cents` = 应扣月合计 − 前一笔快照里认领的数（只数前几笔里这个人计发的那些）；前一笔认领得不少时是 0 |
| `tax_differences_on_a_closed_month_correct_the_tax_already_withheld` | 挂在已封账月份上的税款差额（补充口径 C）：装配下一期时那个月的已预扣税额 = 存下的 R − 差额之和（退还多扣的正数让累计变小、补收少扣的负数让累计变大）；同期的前几笔照样更正 `already_withheld_cents`；作废那笔之后变回去；挂在已作废月份里的记录不算；已封账月份自己的快照和 `replay` 不变 |
| `a_person_who_is_not_paid_gets_a_zero_tax_context` | 不计发的人装配出的 `tax` 全是零（`history` 全零、`sibling = None`、`extra_deduction_cents = 0`），只有 `agent_tax_cents` 照名单行 |
| `moving_a_closed_month_into_another_tax_period_does_not_double_the_months` | `correct_pay_date` 把一个已封账月份挪到另一个已封账月份的税款所属期 → 之后那一期装配出的 `history.months_employed` 仍只按税款所属期数 |
| `employed_dates_cover_a_partial_month_and_are_none_for_a_full_month` | 月中入职的人 `employed` 是入职日到月末；月中离职的是月初到离开的前一天；整月的人是 `None` |
| `ensure_editable_gives_the_fixed_message_for_a_closed_period` | 提示文字和总纲 2.3 一字不差；作废的月份另一种提示 |
| `tax_amounts_from_a_snapshot_match_what_calculate_computes` | 3.4 节"怎样从快照取回一笔的数"：同一个已封账月份的快照，服务层调 `payroll_run::tax_amounts(&快照输入的 items, &这个人的 adjustments, &存下的 amounts)` 取回的收入、专项扣除、手工的其他扣除三项，就是 `calculate` 当时传给 `tax_for_period` 的本笔三项。`calculate` 没把这三项留在结果里，这样盯：取回的三项加上快照输入里实际认领的 `tax.extra_deduction_cents` 拼成 `current`，连同快照输入里的 `history`、`already_withheld_cents`、`claims_month` 和那一期的个税参数再调一次 `tax::tax_for_period`，`this_tax_cents` 等于存下的 R（挑没被改成扣缴端的数的人）；三项里任何一项错了，这个等式就不成立 |
| `a_rehired_person_keeps_their_cumulative_numbers` | 复职的人期初数和以前的月份接着算，离开的月份不计入任职月份数 |
| `a_member_whose_standard_and_roster_method_disagree_is_skipped_with_a_hint` | 名单口径和薪酬标准的发法不一致时进 `skipped`，提示"重新取名单" |

**`pay_periods.rs`（WP10）**

| 用例 | 验证什么 |
|---|---|
| `the_same_month_cannot_be_created_twice` | 建过（含已作废）的月份再建被拒 |
| `a_new_month_must_come_after_the_last_one` | 不能补建过去的月份 |
| `the_tax_period_follows_the_pay_date_when_not_given` | 没给税款所属期时按发放日期所在月带出；给了就用给的 |
| `the_roster_takes_people_in_service_with_a_pay_policy` | 在岗、待岗、内退进；退休、未入职不进；当月离职的进；月中入职且已办入职变动的进 |
| `early_retired_people_are_taken_as_monthly_pay` | 内退的人 `pay_method = monthly`，在岗的是 `annual` |
| `switching_off_included_requires_a_reason_and_leaves_the_status_alone` | 关掉计发必须选原因；档案状态不变；有日志 |
| `refreshing_the_roster_keeps_switched_off_members_and_never_deletes` | 重新取名单保留已关掉的开关；移出的人 `active = 0`、手工项还在；回来的人 `active = 1` 且开关保留 |
| `a_closed_period_cannot_be_refreshed_or_edited` | 已封账月份的重取、改开关、改说明都被拒，提示是那句固定的 |
| `every_difference_in_member_diff_is_explained` | 借调出去的人 = 不计发 + 原因；内退、当月离职、手工加入各有解释；`unexplained` 只收真解释不了的 |
| `an_old_library_without_the_pay_attribute_gets_the_default_roster` | 把「在岗状态」取值的属性 JSON 改回 `{}`，取名单仍按默认口径 |
| `voiding_a_period_keeps_its_rows_and_the_month_cannot_be_rebuilt` | 作废后名单、手工项还在；同一个月再建被拒 |
| `next_period_defaults_fill_the_next_month_pay_date_and_tax_period` | 库里有月份时下一个月份是最后一个月（含已作废）的下一个月；库里一个月份都没有时是"今天"所在的月；设了发薪日（15 日、次月发）时计划发放日期和税款所属期照它带出；没设发薪日时日期、税款所属期都是空；只设了一条时报错、文字来自领域层；不写库 |
| `remove_member_only_removes_manually_joined_rows_and_needs_a_reason` | 手工加入的人移出后 `active = 0`、行还在、手工项还在、要原因、有日志（`void` / `pay_member`）；原因空着被拒；按规则进名单的人移出被拒，提示去关掉计发；移出后再"重新取名单"不会被带回来 |

**`pay_entries.rs`（WP11）**

| 用例 | 验证什么 |
|---|---|
| `formula_cells_are_empty_before_the_first_calculation` | 没算过时 F～V 为空、`calculated_at` 为空 |
| `calculating_fills_f_to_v_stamps_the_period_and_records_rule_versions` | 算一遍后 F～V 有数、`calculated_at` 有值、`rule_versions_json` 里每个键都有版本 |
| `editing_attendance_deduction_changes_gross_after_tax_and_net` | 改考勤扣款后 J、T、V 跟着变 |
| `formula_cells_cannot_be_typed` | 改 `fixed_wage`、改 `income_tax` 被拒，说清去哪里改 |
| `a_closed_period_cannot_be_edited` | 已封账月份改不了 |
| `a_negative_deduction_is_refused` | 扣款项填负数被拒 |
| `provident_fund_is_rounded_to_yuan_half_away_from_zero_and_reported` | 公积金填 1,234.40 存成 1,234.00、填 1,234.56 存成 1,235.00（到元、四舍五入，总纲 WP11 修订过的例子），都出现在 `rounded_cells`，预览里那一格的 `rounded` 为真 |
| `a_paste_with_one_bad_cell_previews_six_cells_and_writes_nothing` | 粘贴 3 人 × 2 格：预览 6 格，一格不是数字时 `error_cells = 1` 且整批不写；预览里的 `changes` 是去重之后要写的那一份，每一格带着工号、姓名、项目名称 |
| `the_log_names_the_source_that_was_passed_in` | `set_entries(.., EntrySource::Single / Pasted / Imported)` 之后日志里分别写"来自单格 / 粘贴 / 导入"，`EntryEditReport.source` 和传入的一样（总纲 WP11 修订版加） |
| `payroll_lines_carry_how_each_person_joined` | `payroll(month)` 的每一行带着 `joined_by`：按规则带出的人是 `JoinSource::Rule`、`add_member` 加进去的是 `JoinSource::Manual`；被 `remove_member` 移出的人不再出现在行里（总纲 WP11 第 2 轮修订加） |
| `needs_recalc_turns_on_after_inputs_change_and_off_after_recalculating` | 改了薪酬标准之后 `needs_recalc = true`，再算一遍变回 `false` |
| `an_overridden_tax_cell_survives_recalculation_with_a_fresh_system_number` | `override` 的 R 重算后不变，`system_cents` 是当前的系统数 |
| `clearing_an_override_restores_the_system_number` | `clear_override` 之后 R 等于系统数、`origin = calculated` |
| `a_missing_rule_does_not_stop_manual_entries_from_being_saved` | 缺参数时手工项照常保存、公式格仍为空、`needs_recalc = true`；显式的"计算"报"还没有设置××" |
| `payroll_of_a_closed_period_reads_stored_cells_only` | 已封账月份改了薪酬标准后页面不变、`needs_recalc = false` |

**`pay_standards.rs`（WP12）**：`a_new_segment_cuts_the_previous_one_at_the_month_before`（新增一段后旧的截止到上一个月）；`a_segment_in_the_middle_needs_both_dates_to_fit`（两头填对通过，重叠报错）；`negative_amounts_and_reversed_dates_are_refused`；`voiding_the_latest_segment_reopens_the_previous_one`；`a_segment_reaching_into_closed_months_returns_the_hint_and_changes_nothing_stored`；`summaries_in_the_log_never_contain_amounts`；`salary_standards_rows_carry_employee_number_name_and_department`（返回的每一行带工号、姓名、部门名称，修订版）。

**`pay_tax_data.rs`（WP13）**：`overlapping_deductions_of_the_same_kind_are_refused`；`negative_amounts_and_reversed_months_are_refused`；`a_deduction_starting_in_a_closed_tax_period_returns_the_hint_without_blocking`（已封账月份的数不变，提示语和二期方案 5.6 的原句逐字一致）；`tax_deduction_rows_carry_employee_number_name_and_department`（修订版）；`saving_openings_again_only_touches_people_in_the_list`；`an_amount_above_the_reference_standard_warns_but_saves`；`openings_that_fail_check_opening_are_refused_and_nothing_is_written`（截至月份不在这一年度、月份数超过截至月份的月份数、累计金额为负各一种，文字来自领域层；被拒时 `Issues` 每一条的 `field` 是那个人的工号、文字以"某（工号）："开头，两个人同时出错就是两条——界面按它选中那个人，总纲 3.6 第 2 轮修订）；`openings_are_checked_with_the_tax_params_of_the_month_they_stop_at`（截至 2025-12 的期初数用税款所属期 2025-12 那一期的减除费用和预扣率表核对，不是现行的——两版参数不同时"累计已预扣税额比按累计算的还多"这条提醒判得不一样；别的工资规则缺了不影响期初数的保存和核对；两个个税键在那一期没有版本时也照常保存：三条 `Err` 照拦，提醒按参考值算、文字带"按参考的个税参数"；`domain.md` 3.1、总纲 3.6 第 2 轮修订）；`an_opening_with_more_tax_than_its_income_justifies_is_saved_with_a_warning`（`domain.md` 4.4 那组数：已预扣 600.00 而按累计算只有 459.96 → 保存成功，返回的 `warnings` 里是带工号、姓名的 `TaxOpeningWarning`，文字含"还多"）；`default_months_follow_the_entry_date_and_pass_check_opening`（`tax_opening_drafts`：1 月入职、截至 5 月估 5；10 月入职、截至 5 月估 0；估出来的数原样保存不被 `check_opening` 拒；已录过的人 `recorded = true`）。

**`pay_rules.rs`（WP14）**：`invalid_values_are_refused_with_the_domain_message`；`saving_the_same_key_and_month_overwrites`；`voiding_a_version_falls_back_to_the_previous_one`；`an_item_with_a_formula_cannot_be_stopped`；`two_items_cannot_share_a_formula`（说成人话）；`renaming_an_item_renames_the_column_in_the_payroll_view`；`the_log_never_contains_the_value`；`a_new_item_without_a_code_gets_one_from_the_service`（`code` 为空时起 `custom_` 加流水号，保存后能按编码取到；带了编码的原样用；编码里有大写字母或横线被拒；总纲 WP14 修订版加）；`an_export_header_is_saved_and_an_empty_one_falls_back_to_the_name`（4.10 节）。

**`pay_adjustments.rs`（WP15）**：`back_pay_and_back_deduct_need_an_origin_month_and_a_reason`；`a_back_deduction_must_be_negative`；`no_tax_needs_a_category`；`adjustments_only_land_on_open_months`；`adjustment_rows_carry_employee_number_and_name`（修订版）；`voiding_an_adjustment_restores_r_and_v`；`a_merged_back_pay_raises_r_but_not_j`；`a_no_tax_back_pay_raises_v_but_not_r`；`a_reissued_payment_leaves_cumulative_income_unchanged`（二期方案第 8 章点名的那个）；`save_adjustments_writes_all_or_nothing`（选 3 人、其中一人不在名单里 → 整批不写，`Issues` 的 `field` 是那个人的工号；全过 → 3 条记录、一次重算、一条日志，总纲 WP15 修订版加）；`a_tax_difference_needs_a_closed_origin_month_matching_sign_and_category`（原月份不是已封账的、正负号和名目对不上、计税方式不是"不计税"各被拒）；`a_tax_difference_only_reaches_net_pay_and_moves_the_cumulative_to_the_agent_number`（登记一笔"退还多扣的税款"后本月 V 多这一笔、J 和 R 不变；下月装配出的 `history.tax_paid_cents` 等于扣缴端的数，下月的 R 与扣缴端一致）；`voiding_a_tax_difference_moves_the_cumulative_back`（作废那笔后累计变回去；总纲 WP15 修订版加）；`a_refund_of_tax_difference_cannot_exceed_what_the_origin_month_actually_withheld`（原月份存下的 R 是 200.00，已登记一笔 +150.00 的税款差额：再登记 +60.00 被拒，文字含"在系统里实际扣了 200.00，最多还能退 50.00"，一笔都不写（放在 `save_adjustments` 里和别人的混在一起也整批不写；`employees` 里同一个人写了两行时直接拒）；+50.00 通过；修改那条 +150.00 时不把它自己算进已登记——改成 +180.00 通过、+210.00 被拒；补收（负数）没有上限；4.6 节第 6 条，总纲 WP15 第 2 轮修订加）；`no_tax_checkboxes_are_stored_as_zero_even_if_submitted_true`（"不计税"的发放提交上来时两个勾选都是 true，存下去 `in_gross`、`in_union_base` 都是 0；选别的计税方式时照提交的写；总纲 8.7 对评审"领域 2"的裁定）。

**`pay_tax_check.rs`（WP16）**：`after_entering_agent_figures_every_person_has_three_numbers`；`people_without_agent_figures_are_counted`；`applying_agent_tax_makes_r_the_agent_number_keeps_the_system_number_marks_the_override_and_logs`；`unresolved_drops_to_zero`；`figures_go_on_the_later_month_when_two_months_share_a_tax_period_and_the_comparison_sums_both`；`applying_agent_tax_on_the_later_month_subtracts_the_earlier_months_tax`；`entering_a_missed_deduction_and_recalculating_clears_the_difference`；`figures_cannot_be_entered_on_the_earlier_month`；`applying_agent_tax_is_refused_while_an_earlier_month_of_the_same_period_is_open`；`the_system_number_of_a_closed_earlier_month_comes_from_its_entries`（前一笔的 R 被改成扣缴端的数之后封账：合起来的系统数取前一笔 `pay_entry.system_cents`，不是生效的 R）。

**`pay_closing.rs`（WP17）**：`close_check_blocks_when_never_calculated`；`close_check_blocks_when_inputs_changed_after_calculating`；`close_check_blocks_on_unresolved_tax_differences`；`close_check_blocks_on_people_without_agent_tax`；`the_earlier_month_of_a_shared_tax_period_closes_without_agent_figures`（同期的前一笔不查扣缴端税额：`without_agent_tax = 0`，不写说明也能封账）；`close_check_blocks_on_negative_rows_without_a_note`；`close_check_blocks_on_people_who_cannot_be_calculated`；`close_check_blocks_when_an_earlier_month_of_the_same_tax_period_is_open`（同时断言 `must_close_first` 里是那一个月）；`close_check_blocks_while_an_earlier_tax_period_of_the_year_is_open`（本纳税年度里税款所属期更早的月份还在编辑中 → 拦住，文字含"个税按税款所属期先后累计"；`must_close_first` 里是那几个月、工资月份从小到大）；`an_open_month_in_an_earlier_tax_year_does_not_block_closing`（`must_close_first` 是空的）；`close_check_blocks_with_the_domain_message_when_a_rule_has_no_version_left`（算过之后把某个必需参数仅有的一版作废：拦住，文字是领域层那句"还没有设置「××」，请到工资规则里填入并核对"、这一条的 `field` 是 `close`，`needs_recalc = true`；`changes` 照列、`notable` 全为 false；4.8 节第 3 条）；`a_note_waives_the_missing_agent_figures`；`closing_writes_one_snapshot_per_member_including_those_not_paid_and_locks_the_month`（状态、`planned_pay_date` 写成传入的日期、`closed_at`、`rule_versions_json` 定稿、日志里"共 N 人（计发 M 人）"两个口径）；`close_check_compares_this_month_with_the_previous_one`（上个月的合计、每一项的变化和比例算得对：`change_cents = this − last`，`change_ratio` 是一位小数的百分数文字（上个月 1,000.00、本月 1,123.00 → `12.3%`；上个月是 0 或没有这一项时 `None`），比例全用 `Decimal` 算；比例达到 `pay.close_change_ratio` 的 `notable = true`（恰好等于阈值也算，4.8 节第 10 条"不小于"），上个月为 0 而本月不为 0 的也算；库从没设置过 `pay.close_change_ratio` 时照样算得出、按参考值 0.10 判，`rule_versions_json` 里没有这个键；上个月不存在或已作废时 `previous = None`、没有对比；上个月还在编辑中时 `previous` 照样给、`previous.status` 是编辑中，`this_month.status` 也是编辑中；总纲 WP17 修订版和第 2 轮修订加）；`after_closing_members_entries_and_adjustments_are_refused_by_the_service`；`correcting_the_pay_date_moves_the_tax_period_appends_to_every_appendix_and_changes_no_amount`；`replaying_a_closed_period_matches_everyone`；`tampering_with_a_result_json_makes_the_replay_report_a_mismatch`（`mismatches` 里带着工号、姓名和项目名称）；`a_snapshot_that_cannot_be_decoded_is_counted_and_explained_in_notes`（`matched + 不一致 == rows`，原因在 `notes` 里）；`changing_inputs_after_closing_does_not_change_the_replay`。

**`pay_standards_import.rs`（WP18）**：`preview_counts_inserts_updates_unknown_numbers_and_bad_amounts`；`apply_does_nothing_and_makes_no_backup_when_there_are_errors`；`apply_backs_up_before_import_and_links_the_new_segments`；`apply_is_logged`；`the_workbook_written_by_the_fixture_function_reads_back`（`write_standards_workbook` 写出的文件能被 `preview_standards_import` 读回，行数、金额、生效月份都一样；总纲 WP18 修订版加）。

**`pay_imports.rs`（WP19）**：`xls_and_xlsx_are_both_read`；`the_agent_tax_preview_lists_matched_duplicate_and_unmatched_rows`（只有未匹配的行时 `has_errors = false`）；`unmatched_rows_in_the_agent_tax_file_are_skipped_without_blocking_the_rest`（工号不在名单里、本月不计发的行不写入、算进"跳过"，其余的照常写入）；`a_name_mismatch_keeps_the_employee_number_and_warns`；`a_bad_amount_in_the_agent_tax_file_writes_nothing`；`the_agent_tax_workbook_written_by_the_fixture_function_reads_back`（`write_agent_tax_workbook` → `preview_agent_tax_import`；修订版加）；`a_sheet_file_only_takes_manual_columns_and_previews_like_a_paste`（预览里的 `changes` 原样交给 `set_entries(.., EntrySource::Imported)` 就写进去了，备注那一列也进来）；`a_deduction_import_refuses_overlaps_and_writes_nothing_on_errors`。

**`pay_export.rs`（WP37）**：`the_workbook_has_the_23_columns_in_order_with_the_header_on_row_1`（表头取 `export_header`、空着用项目名称，修订版）；`every_cell_equals_the_payroll_view_and_the_critical_illness_is_merged`；`people_not_paid_are_absent_and_id_numbers_are_masked`；`without_monthly_people_there_is_only_one_sheet`；`exporting_is_logged`；`file_names_carry_the_company_short_name_and_the_wage_month`（`export_file_names` 形如"公司简称工资表YYYYMM""公司简称工资条YYYYMM"，不含扩展名；总纲 WP37 修订版加）。

**`pay_slips.rs`（WP38）**：`one_block_per_person_with_the_same_amounts_as_the_payroll_view`。

**`pay_sample.rs`（WP39）**：`the_sample_library_calculates_both_months_and_replays_the_closed_one`（逐人逐格对 `delivery.md` 3.9 的手算核对表）；`top_up_twice_adds_payroll_data_once`；`demo_months_follow_the_timestamp_not_the_clock`（已封账的是 `at` 所在月的上一个月、编辑中的是 `at` 所在月；`calculated_at`、`closed_at` 和日志时间是 `at`；`TopUp.payroll` 是这两个月份的文字）。

**`payroll_flow.rs`（WP41）**：`the_closing_drill_runs_end_to_end`——二期方案第 8 章的封账演练，每一步都有断言（步骤清单在 `delivery.md` 5.3；⑦ 里"退还多扣税款"那一笔是"税款差额"，加断言"下月 R 与扣缴端一致、作废那笔之后累计变回去"，总纲 8.6 对交付分册的要求）。

**`pay_early_retirement.rs`（WP33，条件包）**：`early_retirement_generates_a_monthly_standard_and_cuts_the_annual_one`；`undoing_the_change_voids_the_generated_standard_and_reopens_the_previous_one`；`importing_an_early_retirement_roster_generates_standards_and_keeps_the_amounts_on_the_record`；`the_early_retirement_roster_shows_the_current_standard_and_the_latest_closed_net`。

**`pay_reconcile.rs`（WP40）**：`one_fabricated_month_matches_person_by_person`；`two_months_in_a_row_share_one_temporary_library_so_the_second_months_r_matches`（带了扣除与期初数的表）；`without_deductions_the_tax_column_reports_a_broken_chain`（其余列照常比，报告首页写明缺了输入）；`a_duplicate_name_without_a_mapping_table_stops_the_run`；`the_reconcile_example_compiles`（总纲 WP40 修订版的验收）。

### 7.3 一期要跟着改的测试

| 测试 | 怎么改 |
|---|---|
| `crates/hr-storage/tests/storage.rs:419-423`、`:228-249` | 见 1.6 节 |
| `crates/hr-app/tests/service.rs:145-177` | 字典数量 20 → 23（WP4） |
| `crates/hr-app/src/seed.rs:544-569` | 清单加三种新字典（WP4） |
| `crates/hr-domain/src/roster.rs:1345` 起的内退名册测试 | 两个金额改成从外面传（WP33） |
| `crates/hr-app/tests/service.rs:1899-1900` | 不改：导入内退名册后内退信息表上的两个金额不变 |

## 八、留给施工时决定的细节

**A. 等总纲裁决的**：没有了。0.2 的 12 条总纲 8.2 已经逐条裁定、契约已改，本分册已按总纲 8.6 跟齐（第二轮修订）；第三轮评审的 5 条意见里要总纲跟着改的，总纲 8.7 也已逐条裁定（`payroll_run::tax_amounts`、`PayLineView.joined_by`、`MonthTotals.status`、`CloseCheck.must_close_first`、`save_tax_openings` 的 `field`、`CUSTOM_PREFIX` 的归属、`pay.close_change_ratio` 缺版本时取参考值），本分册已按 8.7 跟齐（第三轮修订）。还悬着的只有下面 C 里标了"请财务确认"的几条默认口径和标了"未核实"的几件事（第九节）。

**B. 要在施工时量一量、试一试的**

1. **装配和干跑的耗时**。`payroll()` 每次打开页面、`close_check` 每次封账前都要装配一遍、算一到两遍（3.5 节）；几百人是纯计算，估计是毫秒到几十毫秒级，但没有量过。不够快的话先把 `Timeline` 的三查（履历、离职、内退各一次）改成一次取全表（给 `repo/records.rs` 加按月份批量取的函数），再把 `needs_recalc` 改成只在"改过输入"之后才算。
2. **`status_on` 的兜底**。示例数据和升级前登记的履历不带编号快照（`crates/hr-app/src/sample.rs:1419-1441` 的入职履历），状态靠名称反查编码；名称被使用者改过的取值反查不到，按档案上现在的状态算。施工时拿示例库过一遍名单，看有没有人进错。
3. **触发器的错误文字能不能完整取到**。`is_locked_period` 靠 `StorageError::Sqlite` 里带着的那句话；rusqlite 把 `RAISE(ABORT, 文字)` 的文字放在 `SqliteFailure` 的第二个元素里——这是 rusqlite 的一般行为，本仓库里还没有用过，7.1 的存储层测试要盯住。
4. **UPSERT 触发 UPDATE 触发器**只在 SQLite 3.50.4 上验证过（1.2 节），项目的 3.55.0 上由 7.1 的测试再验一次。
5. **`ItemAttrs` 缺 `pay` 时的读取**：serde 对缺失的 `Option` 字段读成 `None` 是一般行为，`ItemAttrs` 没有 `#[serde(default)]`（`crates/hr-domain/src/model.rs:188-195`）；由 WP1 的验收项"不带 `pay` 的旧属性 JSON 反序列化成 `None`"证明。

**C. 口径上的空白——按默认口径先做，答复来了再改（都是"改一个条件"的量）**

6. **任职受雇月份数**：不计发的月份算不算（补充口径 A：默认算，按税款所属期数、一期只算一个月，请财务确认）；系统里没有建工资月份的月份不算——单位中间有哪个月没用系统，那一年之后的期初累计数要重新录一次。
7. **同一个月里离开又复职**（两段在职）：`employed` 只能表示一段，第 1 步按第一段算并给一条提醒；真遇到再决定要不要支持两段。
8. **月中办内退、办待岗的那个月**：整月按新生成的那一段（固定月金额）算（5.1 节）；前半月按年薪算第 1 步不做。
9. **退休当月**：按规则进当月名单、按天折算（二期方案 6.4"月中离职、退休：当月进工资表、按天折算"）；单位实际不发的话用不计发开关关掉。
10. **补差只发给当月名单里计发的人**（4.6 节的校验）。要给已经离开的人退还税款之类，第 1 步在系统外处理；真有需要在契约里加。
11. **手工加入的人怎么移出**：已定——`remove_member`（总纲 3.6，修订版加；4.1 节），只对手工加入的行，要原因、记日志。本分册原来写的"第 1 步没有入口"作废。
12. **编辑中月份改计划发放日期**：总纲 1.2 定了第 1 步不做（新建时填，封账时填的日期就是最后的计划发放日期）；使用者提出要再加用例。
13. **工资表模板导入时"代扣医疗"是合并数**（4.9 节）：大病医疗那一项不动；施工时对照现行表再调。
14. **导出的工作表名、23 列表头的逐字文字**：未核实（总纲 1.6 第 1 条），表头文字是数据（`pay_item.export_header`，空着用 `pay_item.name`；O 列现行表的原文是总纲 1.6 第 8 条），对不上改数据。
15. **薪酬标准的追溯提示要不要顺手算差额**（4.3 节）：算的话只算直接差额（那个月重算和已发的差），不含对以后月份个税累计的影响；做不做由评审定。
16. **发薪日两个参数没有参考值**（问题 22 未答复）：正式库由使用者填；演示版的值由 `delivery.md` 定，说明里写明是演示用的。
17. **自动重算遇到缺参数时"不写公式格、手工项照常保存"**（3.5 节）：这是为了使用者在规则填好之前也能录手工项；评审不要就改回报错、什么都不写。
18. **扣除记录"应扣"的两个边界**（3.4 节第 4、6 步，请财务确认；总纲 8.2 已采纳为默认做法）：(a) 起始月不晚于期初累计数截至月份的那一段不补扣——期初数以扣缴端的数为准，要补就改期初累计数；(b) 同一期前几笔已经封账、之后才登记的扣除（起始月落在这一期），由编辑中的后一笔补认领；前几笔认领多了的（登记后又作废）本笔不往回扣，下一期按累计数自然扣回。
19. **期初累计数默认月份的估法**（4.4 节 `tax_opening_drafts`）：从本纳税年度 1 月和最初入职月份里晚的那个数到截至月份；复职、有过离职的人只能估个大概，以录入的数为准。
20. **新增工资项目的编码起法**（4.5 节）：`custom_` 加三位流水号是技术上的默认做法；前缀常量 `codes::pay_item::CUSTOM_PREFIX` 的归属**总纲 8.7 已经裁定了**（对评审"服务 2"）：归 WP1，放在 `crates/hr-domain/src/model.rs` 的 `codes` 模块里（子模块 `pay_item`，值 `custom_`；`:574` 是 `pub mod codes`）——第一轮草稿写的 `pay_model.rs` 是本分册当时的建议，`codes` 模块不在那个文件里，已按裁定改过（4.5 节）。这一条不用再等谁答复。
21. **对账工具的三个可选输入**（4.12 节）：①② 的文件格式交付分册 5.2.2 已经定了（① 是 `扣除记录` / `期初累计数` 两张工作表，② 是任何带"工号""姓名"两列的工作表），工具照它读；只有 ③ 扣缴申报表的列名没有样例、**未核实**，施工时按拿到的样例定，定不下来就先不支持 `--agent-tax`。税款所属期靠填进去的发薪规则带出，历史表的所属期和它对不上时怎么办，看到第一份真实材料再定。
22. **`save_adjustments` 的日志里列几个姓名**（4.6 节）：不超过 3 人全列、多了列前两个加"等 N 人"，是技术上的默认做法。
23. **`CloseCheck.previous` 在上个月还在编辑中时照样给**（4.8 节第 10 条）：数是它现在存的格（封账先后由第 9 条拦）。已结：总纲 3.6 第 2 轮修订采纳，加了 `MonthTotals.status`，界面分册 5.6 已经写了"上个月还没封账，数字还会变"这一句和按 `must_close_first` 画的"去封 ×× 月"按钮。
24. **更正后小于 0 的已预扣税额**（3.4 节"怎样从快照取回一笔的数"）：已结一半——退还的税款差额现在**由 4.6 节在保存时就拦住**（不能超过"原月份存下的 R − 已登记的税款差额"，总纲 8.7、补充口径 C），所以装配出来的已预扣税额不会是负数；领域层 `tax_for_period` 对负数的检查保留着，只防坏数据，**不按 0 计**（按 0 计等于悄悄吞掉多退的税，还看不出来）。还悬着的一件请财务确认：一笔税款差额只对着一个原月份、受那一个月的上限管，差异跨了几个月的要按月份分开登记——这样够不够。
25. **"变化大"按取整之后的百分数判**（4.8 节第 10 条）：`change_ratio` 写成一位小数的百分数，标不标黄拿这个写出来的数和阈值比，界面上显示多少就按多少判；比例全用 `Decimal` 算。按未取整的比例比也行，只差显示 `10.0%` 却不标黄这种边界，评审不要就改回去。

**D. 本分册加的、评审不要可以删的"加法"**（总纲 8.2 都已采纳）

- 两个 `CHECK (amount_cents >= 0)`（1.2 节）；
- 触发器 `pay_period_locked_reopen`（已封账不能改回编辑中）；
- 触发器把已作废的月份也锁住（0.2 第 6 条）；
- `recalculate_in` 的第二遍计算（3.5 节第 3 步，为了刷新 `system_cents`）；
- `close_check` 第 8、9 条"封账的先后顺序"（0.2 第 7 条，补充口径 D）；
- 不计发的人 `tax` 装配成零（3.3 节第 9 步）——`calculate` 本来就跳过他们，写成零只是为了快照里不留下"好像认领过扣除"的数。

**E. 结构上的小决定**

- 领域层的十个结构体带不带创建、修改时间和操作人（2.1 节末尾）；`PayAdjustment.category` 的类型已定（总纲 3.1.7：`Option<NoTaxCategory>`，库里空串表示没有）；`ReplayReport.notes` 已进总纲 3.6；快照附录条目的字段够不够以后用（退票重发等第 3 步再加 `kind`）。
- `save_pay_item` 新建项目时的编码：已定由服务层起（4.5 节，C20）。
- `rule_versions_json` 只含计算要用的键（不含发薪日两个键；`pay.close_change_ratio` 在里面）；输入和快照的 `items` 含停用的项目（停用的不进计算；已封账月份里后来停用的项目靠它和 `pay_entry` 关联 `pay_item` 解释历史格，3.3 节第 1 步）。
- 写工作簿的两个行类型 `StandardsImportRow`、`AgentTaxImportRow` 的字段（3.6 节）是本分册定的——总纲 3.6 只定了函数名和列的含义；字段不合适施工时改，不影响契约。

## 九、未核实事项

| # | 什么没核实 | 怎么核实 |
|---|---|---|
| 1 | 迁移 004 的草案只在 Python 自带的 SQLite 3.50.4 上试跑过，**没有在项目锁定的 SQLite 3.55.0**（`rusqlite 0.44.0` bundled，根 `Cargo.toml:55`；`libsqlite3-sys-0.41.0` 的 `sqlite3.c:470`）上跑过 | WP2 做完后 `cargo test -p hr-storage` |
| 2 | 触发器拒绝时 rusqlite 能否完整取到 `RAISE` 的那句话（`is_locked_period` 靠它） | 存储层测试 `a_closed_period_rejects_every_write_…` 断言原因文字 |
| 3 | `ItemAttrs` 缺 `pay` 时 serde 读成 `None` | WP1 的验收项 |
| 4 | 几百人规模下装配、干跑、两遍计算的耗时 | 施工时拿示例库量 |
| 5 | 现行表的工作表名、23 列表头的逐字文字 | 使用者拿脱敏副本确认（总纲 1.6 第 1 条） |
| 6 | 扣缴端导出、导入文件的格式 | 经办人给样例（总纲问题 24） |
| 7 | 一期导入写内退记录的具体位置：`crates/hr-app/src/import/write.rs:98` 起的 `write_person` 本分册只读到函数头，没有逐行读；`from_early_retirement_in` 的接入点（5.4 节）施工时要对着代码核对 | WP33 施工时读 `write.rs:98-206` |
| 8 | `crates/hr-domain/src/roster.rs:1345` 起的内退名册测试只看了开头（到 `:1360`），改法（从外面传两个金额）要读完整个测试再定 | WP33 施工时 |
| 9 | `crates/hr-ui/src/support.rs` 的 `confirm`（`:117`）、`impact_block`（`:158`）、`ReasonForm`（`:356`、`calm` `:376`）只核对了行号，没有读实现 | 以 `ui.md` 为准 |
| 10 | `status_on` 对示例数据（履历不带编号快照）重放出来的状态是否个个正确 | 第八节 B2，施工时拿示例库过一遍 |
| 11 | 总纲 1.6 列的八条（表头文字、扣缴端格式、政策参数的现行值、法定节假日清单、组件库"写剪贴板"、GPUI Kit 1.0.0 上的输入法实测、21.75 的依据、现行表 O 列表头的原文）本分册同样没有核实 | 同总纲 1.6 |
| 12 | 本分册没有运行任何 cargo 命令：`fmt`、`clippy`、`test` 一项都没跑；文中所有"同一期的做法"都是读代码得出的，不是跑出来的 | 各工作包做完后按总纲第五章的清单跑 |
| 13 | 第二轮回改时引用的几处，只核对了总纲和交付分册的文字、没有再读代码：`crates/hr-app/tests/service.rs:2630` 那条"第二次补缺不再记日志"的断言（总纲 8.1 说它核对过）；`pay.close_change_ratio` 的参考值 0.10（总纲 3.3、3.5 的文字）；对账工具 ①② 两个可选输入的文件格式（4.12 节，照 `delivery.md` 5.2.2 的文字写，没有见到样例文件；③ 的列名见第 6 行）；`StandardsImportRow`、`AgentTaxImportRow` 的字段合不合界面测试的用（3.6 节，由 WP18、WP19 的测试说话） | WP39、WP17、WP40、WP18、WP19 施工时 |
| 14 | 第三轮修订引用的三处代码只核对了源码里的行、没有编译运行：`crates/hr-domain/src/model.rs:574`（`pub mod codes`，`CUSTOM_PREFIX` 要加在它里面——现在还没有）；`rust_decimal` 1.43.0 的 `round_dp_with_strategy`（`src/decimal.rs:1502`）和 `Decimal::from(i64)`（`:2040`）；`crates/hr-domain/src/money.rs:32` 用的取整策略 | WP1 的验收、WP17 的测试 `close_check_compares_this_month_with_the_previous_one` |
