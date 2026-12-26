-- 004：二期第 1 步"月度工资表"——十张表、索引和封账用的触发器。
-- 字段与 docs/phase2-dev-plan.md 第 3.1 节的契约逐列对应；要改字段先改契约。
-- 只追加：不改一期任何一张表的结构和数据。预置数据（工资项目、三种字典、五种操作类型）不写在这里，
-- 由 hr-app 的 seed.rs 每次启动按编码补齐；参数的参考值也不写进正式库，由使用者核对后保存。
-- 约定同一期（001_init.sql 文件头）：日期存 YYYY-MM-DD，年月存 YYYY-MM，金额存整数"分"（可空表示"没填"），
-- 布尔存 0/1，枚举存英文编码，结构化内容存 JSON 文本。作废不删除；唯一约束一律写成"未作废的里面唯一"。
-- 名单、工资表、补差记录九个触发器拒绝写入时说的那句话，和 hr-storage 里 repo::pay::PERIOD_LOCKED_MESSAGE 一字不差
-- （存储层测试盯着）；要改这句话，脚本和 Rust 常量一起改。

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

-- 封账不可逆：已封账的月份不能改回编辑中，在库的层面堵死"解除封账"（总纲 3.1.11）
CREATE TRIGGER pay_period_locked_reopen BEFORE UPDATE OF status ON pay_period
WHEN OLD.status = 'closed' AND NEW.status <> 'closed'
BEGIN
    SELECT RAISE(ABORT, '已封账的工资月份不能改回编辑中');
END;
