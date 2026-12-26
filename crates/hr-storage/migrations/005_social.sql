-- 005：二期第 2 步"社保公积金"——三张新表、pay_adjustment 的追加列、欠款台账的封账触发器。
-- 字段与 docs/phase2-step2/dev-plan.md 1.1 节的契约逐列对应；要改字段先改契约。
-- 只追加：不改一期和 004 任何一张表的结构与数据。**预置工资项目（六个社保项目）一个都不改**——
-- 六项代扣切不切成"按基数和比例算"，由使用者在"缴费参数"页录完参保、基数、参数之后点"启用自动计算"
-- 才切换（dev-plan 0.5）；升完级、没启用的库里 K～P 照旧手工录入。
-- 约定同一期（001_init.sql 文件头）：年月存 YYYY-MM，金额存整数"分"，布尔存 0/1，枚举存英文编码。
-- 作废不删除；唯一约束一律写成"未作废的里面唯一"。
-- social_arrears 三个触发器拒绝写入时说的那句话，和 004 里九个触发器、hr-storage 的
-- repo::pay::PERIOD_LOCKED_MESSAGE 一字不差（存储层测试盯着）；要改这句话，脚本和常量一起改。

-- ---------- 参保信息：一人一险种可有多段，段不重叠 ----------
-- 段重叠由服务层拦（照 payroll::check_segments 的做法）；参保机构不按人维护（主会话定的简化）。
-- 不建封账触发器：这是主数据的日期段，按二期方案 5.6"封账只锁结果、不锁输入"，
-- 新段可以起始于已封账月份；已封账月份不重算，靠快照复算。
CREATE TABLE social_enrollment (
    id            INTEGER PRIMARY KEY,
    employee_id   INTEGER NOT NULL REFERENCES employee (id),
    -- 险种：pension / medical / unemployment / maternity / injury / hpf（法定的六项，不开放增删）
    kind          TEXT NOT NULL,
    -- own（本单位缴）/ other_unit（其他单位缴）/ none（不缴）
    status        TEXT NOT NULL,
    -- 起始缴费月份（YYYY-MM）；起始月 ≤ 缴费月份就整月缴，不按天折算
    start_month   TEXT NOT NULL,
    -- 截止月份（含）；空表示一直有效（同 salary_standard 的写法）
    end_month     TEXT,
    note          TEXT NOT NULL DEFAULT '',
    voided        INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    created_by    TEXT NOT NULL DEFAULT '',
    updated_by    TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX social_enrollment_segment_unique ON social_enrollment (employee_id, kind, start_month)
    WHERE voided = 0;
CREATE INDEX social_enrollment_employee ON social_enrollment (employee_id);

-- ---------- 缴费基数：一人一险种可有多段，段不重叠（结构和参保信息同构） ----------
-- base_cents 是截断上下限之前的登记值；截断在计算里做，库里的登记值保持原样。
CREATE TABLE social_base (
    id            INTEGER PRIMARY KEY,
    employee_id   INTEGER NOT NULL REFERENCES employee (id),
    kind          TEXT NOT NULL,
    base_cents    INTEGER NOT NULL CHECK (base_cents >= 0),
    start_month   TEXT NOT NULL,
    end_month     TEXT,
    note          TEXT NOT NULL DEFAULT '',
    voided        INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    created_by    TEXT NOT NULL DEFAULT '',
    updated_by    TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX social_base_segment_unique ON social_base (employee_id, kind, start_month)
    WHERE voided = 0;
CREATE INDEX social_base_employee ON social_base (employee_id);

-- ---------- 欠款台账：记产生和手工收回；通过工资的补扣仍然复用 pay_adjustment ----------
-- 欠款是计算结果，所属月份封账后随工资表一起冻结（下面的触发器）；作废封账月份的欠款行也被拦，
-- 更正走之后月份的手工收回。amount 是本笔的带符号金额：正数是产生的欠款（auto / manual），
-- 负数是手工收回（source = manual，本人交现金、离职结算这类不从工资扣的收回）。
CREATE TABLE social_arrears (
    id            INTEGER PRIMARY KEY,
    employee_id   INTEGER NOT NULL REFERENCES employee (id),
    period_id     INTEGER NOT NULL REFERENCES pay_period (id),
    amount_cents  INTEGER NOT NULL CHECK (amount_cents <> 0),
    -- auto（计算时自动记，重算时程序整批重写）/ manual（手工登记的产生和手工收回）
    source        TEXT NOT NULL DEFAULT 'manual',
    -- 必填；自动记的写"YYYY-MM 社保个人部分工资不够扣"
    reason        TEXT NOT NULL,
    voided        INTEGER NOT NULL DEFAULT 0,
    void_reason   TEXT NOT NULL DEFAULT '',
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    created_by    TEXT NOT NULL DEFAULT '',
    updated_by    TEXT NOT NULL DEFAULT ''
);
CREATE INDEX social_arrears_employee ON social_arrears (employee_id);
CREATE INDEX social_arrears_period ON social_arrears (period_id);

-- pay_adjustment 追加一列：程序自动生成的"补扣欠款"记录标 1，重算时程序可以整批重写这种记录；
-- 使用者手工登记的补差永远是 0。追加列有 002 迁移（员工照片）的先例。已有记录按默认值 0 读。
ALTER TABLE pay_adjustment ADD COLUMN auto INTEGER NOT NULL DEFAULT 0;

-- ---------- 欠款台账的封账触发器（红线 4 的第二道防线，写法照 004） ----------
CREATE TRIGGER social_arrears_locked_insert BEFORE INSERT ON social_arrears
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id = NEW.period_id AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER social_arrears_locked_update BEFORE UPDATE ON social_arrears
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id IN (OLD.period_id, NEW.period_id) AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;

CREATE TRIGGER social_arrears_locked_delete BEFORE DELETE ON social_arrears
WHEN EXISTS (SELECT 1 FROM pay_period WHERE id = OLD.period_id AND status <> 'open')
BEGIN
    SELECT RAISE(ABORT, '这个工资月份已封账或已作废，不能再修改');
END;
