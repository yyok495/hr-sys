-- 迁移 001：建表。已经发布的迁移脚本不再修改，表结构有变化就追加新的脚本（规范第 5 节）。
-- 约定：日期存 YYYY-MM-DD 文本，按月的日期存 YYYY-MM；金额存整数"分"；字典类字段存取值编码。
-- 没有物理删除：作废用 voided 或 status 表示，作废的记录仍然留在库里。
-- 带时间戳的表都有 created_at / updated_at，关键表另带 created_by / updated_by。

-- ---------- 基础档案：组织与岗位 ----------
CREATE TABLE unit (
    id          INTEGER PRIMARY KEY,
    code        TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    short_name  TEXT NOT NULL DEFAULT '',
    sort_order  INTEGER NOT NULL DEFAULT 0,
    status      TEXT NOT NULL DEFAULT 'active',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    created_by  TEXT NOT NULL DEFAULT '',
    updated_by  TEXT NOT NULL DEFAULT ''
);

CREATE TABLE department (
    id          INTEGER PRIMARY KEY,
    unit_id     INTEGER NOT NULL REFERENCES unit (id),
    -- 一级部门的上级为空
    parent_id   INTEGER REFERENCES department (id),
    code        TEXT NOT NULL,
    name        TEXT NOT NULL,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    status      TEXT NOT NULL DEFAULT 'active',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    created_by  TEXT NOT NULL DEFAULT '',
    updated_by  TEXT NOT NULL DEFAULT '',
    UNIQUE (unit_id, code)
);

CREATE TABLE position (
    id          INTEGER PRIMARY KEY,
    code        TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    status      TEXT NOT NULL DEFAULT 'active',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    created_by  TEXT NOT NULL DEFAULT '',
    updated_by  TEXT NOT NULL DEFAULT ''
);

CREATE TABLE job_grade (
    id          INTEGER PRIMARY KEY,
    code        TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    -- 职级通道（数据字典「职级通道」的编码），通用职级为空
    track       TEXT,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    status      TEXT NOT NULL DEFAULT 'active',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    created_by  TEXT NOT NULL DEFAULT '',
    updated_by  TEXT NOT NULL DEFAULT ''
);

-- ---------- 数据字典 ----------
CREATE TABLE dict_type (
    code        TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    usage       TEXT NOT NULL DEFAULT '',
    -- business（业务字典）/ national_standard（国家标准）/ system_builtin（系统内置，只读）
    group_kind  TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE dict_item (
    id           INTEGER PRIMARY KEY,
    type_code    TEXT NOT NULL REFERENCES dict_type (code),
    -- 取值编码，数据里实际保存的值
    code         TEXT NOT NULL,
    name         TEXT NOT NULL,
    sort_order   INTEGER NOT NULL DEFAULT 0,
    description  TEXT NOT NULL DEFAULT '',
    enabled      INTEGER NOT NULL DEFAULT 1,
    -- 取值上挂的属性（JSON 文本），目前只有「在岗状态」用到
    attrs        TEXT NOT NULL DEFAULT '{}',
    -- 程序依赖的取值：不能停用，合并时只能作为保留的那一个
    builtin      INTEGER NOT NULL DEFAULT 0,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    updated_by   TEXT NOT NULL DEFAULT '',
    UNIQUE (type_code, code)
);

-- ---------- 系统参数与界面设置 ----------
CREATE TABLE app_parameter (
    key             TEXT PRIMARY KEY,
    value_text      TEXT NOT NULL,
    effective_from  TEXT,
    note            TEXT NOT NULL DEFAULT '',
    updated_at      TEXT NOT NULL,
    updated_by      TEXT NOT NULL DEFAULT ''
);

CREATE TABLE app_setting (
    key         TEXT PRIMARY KEY,
    value_json  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

-- ---------- 员工主数据 ----------
CREATE TABLE employee (
    id                              INTEGER PRIMARY KEY,
    employee_no                     TEXT NOT NULL,
    unit_id                         INTEGER REFERENCES unit (id),
    name                            TEXT NOT NULL,
    gender                          TEXT,
    ethnicity                       TEXT,
    native_place                    TEXT NOT NULL DEFAULT '',
    birth_date                      TEXT,
    id_type                         TEXT,
    id_number                       TEXT NOT NULL DEFAULT '',
    political_status                TEXT,
    -- 按月的日期存 YYYY-MM
    work_start_date                 TEXT,
    group_entry_date                TEXT,
    company_entry_date              TEXT,
    department_id                   INTEGER REFERENCES department (id),
    position_id                     INTEGER REFERENCES position (id),
    job_grade_id                    INTEGER REFERENCES job_grade (id),
    category_code                   TEXT,
    employment_status               TEXT NOT NULL,
    address                         TEXT NOT NULL DEFAULT '',
    emergency_contact_name          TEXT NOT NULL DEFAULT '',
    emergency_contact_relationship  TEXT,
    emergency_contact_phone         TEXT NOT NULL DEFAULT '',
    remark                          TEXT NOT NULL DEFAULT '',
    voided                          INTEGER NOT NULL DEFAULT 0,
    voided_at                       TEXT,
    created_at                      TEXT NOT NULL,
    updated_at                      TEXT NOT NULL,
    created_by                      TEXT NOT NULL DEFAULT '',
    updated_by                      TEXT NOT NULL DEFAULT ''
);

-- 没作废的员工里工号、身份证号各自唯一
CREATE UNIQUE INDEX employee_no_unique ON employee (employee_no) WHERE voided = 0;
CREATE UNIQUE INDEX employee_id_number_unique ON employee (id_number)
    WHERE voided = 0 AND id_number <> '';
CREATE INDEX employee_department ON employee (department_id);
CREATE INDEX employee_status ON employee (employment_status);

-- ---------- 员工的从表 ----------
CREATE TABLE employment_contract (
    id              INTEGER PRIMARY KEY,
    employee_id     INTEGER NOT NULL REFERENCES employee (id),
    -- 第几次签订，0 是首次
    seq             INTEGER NOT NULL,
    contract_type   TEXT NOT NULL,
    start_date      TEXT NOT NULL,
    -- 无固定期限合同没有终止日
    end_date        TEXT,
    voided          INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    created_by      TEXT NOT NULL DEFAULT '',
    updated_by      TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX contract_seq_unique ON employment_contract (employee_id, seq) WHERE voided = 0;

CREATE TABLE education (
    id          INTEGER PRIMARY KEY,
    employee_id INTEGER NOT NULL REFERENCES employee (id),
    kind        TEXT NOT NULL,
    level       TEXT,
    degree      TEXT,
    school      TEXT NOT NULL DEFAULT '',
    major       TEXT NOT NULL DEFAULT '',
    voided      INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    created_by  TEXT NOT NULL DEFAULT '',
    updated_by  TEXT NOT NULL DEFAULT ''
);

CREATE TABLE qualification (
    id             INTEGER PRIMARY KEY,
    employee_id    INTEGER NOT NULL REFERENCES employee (id),
    kind           TEXT NOT NULL,
    name           TEXT NOT NULL,
    level          TEXT,
    obtained_date  TEXT,
    expiry_date    TEXT,
    voided         INTEGER NOT NULL DEFAULT 0,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL,
    created_by     TEXT NOT NULL DEFAULT '',
    updated_by     TEXT NOT NULL DEFAULT ''
);

-- 变动履历：变动前后的几项存 JSON 文本
CREATE TABLE employment_change (
    id              INTEGER PRIMARY KEY,
    employee_id     INTEGER NOT NULL REFERENCES employee (id),
    change_type     TEXT NOT NULL,
    effective_date  TEXT NOT NULL,
    before_json     TEXT NOT NULL,
    after_json      TEXT NOT NULL,
    reason          TEXT NOT NULL DEFAULT '',
    operator        TEXT NOT NULL DEFAULT '',
    created_at      TEXT NOT NULL
);
CREATE INDEX change_employee ON employment_change (employee_id);

CREATE TABLE departure (
    id                       INTEGER PRIMARY KEY,
    employee_id              INTEGER NOT NULL REFERENCES employee (id),
    leave_date               TEXT NOT NULL,
    reason                   TEXT NOT NULL,
    severance_note           TEXT NOT NULL DEFAULT '',
    severance_amount_cents   INTEGER,
    voided                   INTEGER NOT NULL DEFAULT 0,
    created_at               TEXT NOT NULL,
    updated_at               TEXT NOT NULL,
    created_by               TEXT NOT NULL DEFAULT '',
    updated_by               TEXT NOT NULL DEFAULT ''
);
-- 一人只有一条有效的离职记录；作废后可以重新登记
CREATE UNIQUE INDEX departure_one ON departure (employee_id) WHERE voided = 0;

CREATE TABLE annual_assessment (
    id          INTEGER PRIMARY KEY,
    employee_id INTEGER NOT NULL REFERENCES employee (id),
    year        INTEGER NOT NULL,
    grade_code  TEXT NOT NULL,
    voided      INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    created_by  TEXT NOT NULL DEFAULT '',
    updated_by  TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX assessment_one ON annual_assessment (employee_id, year) WHERE voided = 0;

CREATE TABLE early_retirement (
    id                          INTEGER PRIMARY KEY,
    employee_id                 INTEGER NOT NULL REFERENCES employee (id),
    start_date                  TEXT NOT NULL,
    allowance_before_tax_cents  INTEGER,
    allowance_after_tax_cents   INTEGER,
    voided                      INTEGER NOT NULL DEFAULT 0,
    created_at                  TEXT NOT NULL,
    updated_at                  TEXT NOT NULL,
    created_by                  TEXT NOT NULL DEFAULT '',
    updated_by                  TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX early_retirement_one ON early_retirement (employee_id) WHERE voided = 0;

-- ---------- 月末人数快照、导入、操作日志 ----------
CREATE TABLE headcount_snapshot (
    id                INTEGER PRIMARY KEY,
    -- YYYY-MM
    period            TEXT NOT NULL,
    -- 单位、部门存编号的文字形式；空串表示"合计"（不加这一层的筛选）。
    -- 不用 NULL 是因为唯一约束里 NULL 互不相等，同一个月的合计行会重复插进来。
    unit_id           TEXT NOT NULL DEFAULT '',
    department_id     TEXT NOT NULL DEFAULT '',
    category_code     TEXT NOT NULL DEFAULT '',
    employment_status TEXT NOT NULL,
    headcount         INTEGER NOT NULL,
    created_at        TEXT NOT NULL,
    UNIQUE (period, unit_id, department_id, category_code, employment_status)
);

CREATE TABLE import_batch (
    id           INTEGER PRIMARY KEY,
    file_name    TEXT NOT NULL,
    file_hash    TEXT NOT NULL DEFAULT '',
    imported_at  TEXT NOT NULL,
    operator     TEXT NOT NULL DEFAULT ''
);

CREATE TABLE import_row (
    id         INTEGER PRIMARY KEY,
    batch_id   INTEGER NOT NULL REFERENCES import_batch (id),
    row_no     INTEGER NOT NULL,
    sheet      TEXT NOT NULL DEFAULT '',
    -- 原始值原样保存（JSON 文本），日后可以回查
    raw_json   TEXT NOT NULL,
    -- imported 或 skipped
    status     TEXT NOT NULL,
    errors     TEXT NOT NULL DEFAULT ''
);
CREATE INDEX import_row_batch ON import_row (batch_id);

-- 操作日志不保存敏感值本身
CREATE TABLE audit_log (
    id             INTEGER PRIMARY KEY,
    acted_at       TEXT NOT NULL,
    actor          TEXT NOT NULL,
    action         TEXT NOT NULL,
    entity_type    TEXT NOT NULL,
    entity_id      TEXT NOT NULL DEFAULT '',
    summary        TEXT NOT NULL,
    changed_fields TEXT NOT NULL DEFAULT ''
);
CREATE INDEX audit_log_time ON audit_log (acted_at);
