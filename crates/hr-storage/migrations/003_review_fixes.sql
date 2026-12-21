-- 003：按 2026-12-20 终端用户评审的意见做的改动（使用者 2026-12-21 批准，见 docs/phase1-design.md 第 13 节）。
--
-- 第 1–3 段是结构变化，全部是追加；第 4–6 段会改动现有数据，程序在执行本脚本之前已经自动备份。
-- 日期存 YYYY-MM-DD 文本。已经发布过的迁移脚本不再修改，以后的变化另写 004。

-- 1. 员工：初次进入本公司的日期（复职时"进入本公司时间"改成最近一次入职，这一列保持最初的日期），
--    以及退休计划（退休年龄类别、计划退休日期、确认日期、备注）
ALTER TABLE employee ADD COLUMN first_entry_date TEXT;
UPDATE employee SET first_entry_date = company_entry_date WHERE first_entry_date IS NULL;
ALTER TABLE employee ADD COLUMN retirement_category TEXT;
ALTER TABLE employee ADD COLUMN planned_retire_date TEXT;
ALTER TABLE employee ADD COLUMN retire_plan_confirmed_on TEXT;
ALTER TABLE employee ADD COLUMN retire_plan_note TEXT NOT NULL DEFAULT '';

-- 2. 变动履历：撤销标记，以及变动前后的编号快照（名称查不回原来的部门、职务，撤销时靠快照恢复）。
--    升级前登记的履历快照为空，不能撤销。
ALTER TABLE employment_change ADD COLUMN voided INTEGER NOT NULL DEFAULT 0;
ALTER TABLE employment_change ADD COLUMN voided_at TEXT NOT NULL DEFAULT '';
ALTER TABLE employment_change ADD COLUMN voided_by TEXT NOT NULL DEFAULT '';
ALTER TABLE employment_change ADD COLUMN void_reason TEXT NOT NULL DEFAULT '';
ALTER TABLE employment_change ADD COLUMN before_ref TEXT NOT NULL DEFAULT '';
ALTER TABLE employment_change ADD COLUMN after_ref TEXT NOT NULL DEFAULT '';

-- 3. 离职、内退记录：复职后再次离职、内退会有第二条，"一人一条有效记录"改成"同一日期一条有效记录"，
--    日期最新的一条是现行的
DROP INDEX departure_one;
CREATE UNIQUE INDEX departure_one_per_date ON departure (employee_id, leave_date)
    WHERE voided = 0;
DROP INDEX early_retirement_one;
CREATE UNIQUE INDEX early_retirement_one_per_date ON early_retirement (employee_id, start_date)
    WHERE voided = 0;

-- 4. 退休成为独立的在岗状态：原来按"离职 + 离职原因退休"办理的人转成"退休"状态。
--    离职记录不动，离职人员花名册的"解除合同原因"仍是退休。
UPDATE employee
   SET employment_status = 'retired'
 WHERE employment_status = 'left'
   AND id IN (SELECT employee_id FROM departure WHERE reason = 'retire' AND voided = 0);

-- 5. 状态流转表：库里存的还是升级前的默认值时换成新的默认值（两个 JSON 与 hr-domain 里的常量一字不差，
--    hr-storage 的测试核对）；使用者改过的不动，需要到系统参数里手工补"退休""复职"的流转。
UPDATE app_parameter
   SET value_text = '[{"from":"not_joined","to":"on_duty","change_types":["onboard"]},{"from":"on_duty","to":"early_retired","change_types":["early_retire"]},{"from":"on_duty","to":"standby","change_types":["standby"]},{"from":"on_duty","to":"left","change_types":["leave"]},{"from":"on_duty","to":"retired","change_types":["retire"]},{"from":"standby","to":"on_duty","change_types":["resume"]},{"from":"standby","to":"left","change_types":["leave"]},{"from":"standby","to":"retired","change_types":["retire"]},{"from":"early_retired","to":"left","change_types":["leave"]},{"from":"early_retired","to":"retired","change_types":["retire"]},{"from":"left","to":"on_duty","change_types":["rehire"]},{"from":"retired","to":"on_duty","change_types":["rehire"]}]'
 WHERE key = 'status_flow.transitions'
   AND value_text = '[{"from":"not_joined","to":"on_duty","change_types":["onboard"]},{"from":"on_duty","to":"early_retired","change_types":["early_retire"]},{"from":"on_duty","to":"standby","change_types":["standby"]},{"from":"on_duty","to":"left","change_types":["leave","retire"]},{"from":"standby","to":"on_duty","change_types":["resume"]},{"from":"standby","to":"left","change_types":["leave","retire"]},{"from":"early_retired","to":"left","change_types":["retire","leave"]}]';

-- 6. 教育形式：预置值"在职"改名"非全日制"（终端用户 2026-12-20 评审意见）。名称仍是旧预置值时才改，
--    使用者自己改过的不动
UPDATE dict_item
   SET name = '非全日制'
 WHERE type_code = 'education_mode' AND code = 'in_service' AND name = '在职';
