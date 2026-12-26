//! WP9 的验收：输入装配（`hr_app::pay::input`）和封账拦截（`hr_app::pay::ensure_editable`）的集成测试。
//!
//! 真的开一个数据文件：先用服务打开一次（预置工资项目和字典），再直接开 `hr-storage` 写编造的数据——员工、薪酬标准、
//! 扣除记录、工资月份和名单。已封账的月份按封账的顺序模拟：装配 → 整月计算 → 写公式格 → 一人一行快照 → 改成已封账，
//! 所以装配下一期时读到的快照和格，就是真正的计算写出来的。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值一律写成
//! `yuan("8,700.00")` 这样的元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::input::{Assembled, assemble_readonly};
use hr_app::pay::{ensure_editable, explain_write_error, period_by_month};
use hr_app::{AppError, HrService};
use hr_domain::civil::Date;
use hr_domain::dates::{YearMonth, add_days};
use hr_domain::model::codes;
use hr_domain::model::{
    ChangeFields, Departure, Employee, EmployeeId, EmployeeInput, EmploymentChange, ItemStatus,
    RecordId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    AdjustmentKind, EntryOrigin, JoinSource, NoTaxCategory, PayAdjustment, PayAdjustmentId,
    PayEntry, PayEntryId, PayItem, PayItemId, PayItemKind, PayMember, PayMemberId, PayMethod,
    PayMonth, PayPeriod, PayPeriodId, PayRule, PayRuleId, PaySnapshot, PaySource, PeriodStatus,
    Rounding, SalaryStandard, SalaryStandardId, SnapshotId, StandardSource, TaxAttribute,
    TaxDeduction, TaxDeductionId, TaxMethod, TaxOpening, TaxOpeningId, TaxPeriod,
};
use hr_domain::pay_rule::{self, keys};
use hr_domain::payroll_run::{self, EmployeePayInput};
use hr_domain::snapshot::{self, SnapshotDoc};
use hr_domain::tax::{self, TaxHistory, TaxPeriodAmounts};
use hr_storage::repo;
use hr_storage::{OpenOptions, Storage, StorageError};
use rusqlite::Connection;

/// 测试里所有写入用同一个固定的时间，期望值不随时钟变。
const AT: &str = "2027-03-01 09:00:00";
const BY: &str = "测试用户";
/// 企业年金这类"其他扣除"的手工项，预置项目里没有，测试现加一个（编码带 `custom_` 前缀）。
const ANNUITY: &str = "custom_annuity";

/// 测试甲：年薪制，年度薪酬 180,000.00（固定工资 6,000.00 + 预发绩效 2,700.00 = 应发 8,700.00），代扣养老 2,000.00。
const JIA_ANNUAL: i64 = 18_000_000;
const JIA_GROSS: i64 = 870_000;
const PENSION: i64 = 200_000;

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// 以元为单位的金额换成整数"分"（`8,700.00` → 870000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hr_sys_app_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn day(text: &str) -> Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

fn ym(text: &str) -> YearMonth {
    YearMonth::parse(text).expect("测试月份有效")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn tax(text: &str) -> TaxPeriod {
    TaxPeriod::parse(text).expect("测试税款所属期有效")
}

/// 一个带着预置工资项目、可以直接写库的数据文件。
// 字段按这个顺序声明：Rust 按声明顺序释放字段，数据文件（连同打开的连接）先关掉，临时目录才删得掉（Windows 上
// 文件被占用着是删不了的）；目录放前面会在连接还开着时去删，留下删不掉的目录。
struct Fixture {
    storage: Storage,
    _dir: TempDir,
}

impl Fixture {
    /// 先用服务打开一次（预置工资项目和字典），放掉服务，再直接开数据文件写测试数据。
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        drop(service);
        let (storage, _) =
            Storage::open(&OpenOptions::new(dir.path(), AT)).expect("直接打开数据文件");
        Self { storage, _dir: dir }
    }

    fn conn(&self) -> &Connection {
        self.storage.connection()
    }

    fn item(&self, code: &str) -> PayItem {
        repo::pay::pay_items(self.conn())
            .expect("读工资项目")
            .into_iter()
            .find(|item| item.code == code)
            .unwrap_or_else(|| panic!("没有工资项目 {code}"))
    }

    /// 登记一个人：最初入职日期和进入本公司时间都是 `entry`，在岗。身份证号用不存在的地址码，全部编造。
    fn employee(&self, employee_no: &str, name: &str, entry: &str) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let input = EmployeeInput {
            employee_no: employee_no.to_string(),
            name: name.to_string(),
            id_number: format!("000000{}{sequence:04}", entry.replace('-', "")),
            company_entry_date: Some(day(entry)),
            first_entry_date: Some(day(entry)),
            employment_status: codes::status::ON_DUTY.to_string(),
            ..EmployeeInput::default()
        };
        let mut employee = Employee::new(input);
        repo::employee::insert_employee(self.conn(), &mut employee, AT, BY).expect("写员工");
        employee.id
    }

    /// 登记一段薪酬标准，从 `from` 起一直有效；金额以元为单位给（如 `180,000.00`）。
    fn standard(
        &self,
        employee: EmployeeId,
        method: PayMethod,
        from: &str,
        amount: &str,
    ) -> SalaryStandardId {
        let mut standard = SalaryStandard {
            id: SalaryStandardId(0),
            employee_id: employee,
            method,
            effective_from: ym(from),
            effective_to: None,
            amount_cents: yuan(amount),
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        };
        repo::pay::insert_salary_standard(self.conn(), &mut standard, AT, BY).expect("写薪酬标准");
        standard.id
    }

    /// 登记一条扣除记录，从 `start` 起一直有效；每月金额以元为单位给。
    fn deduction(
        &self,
        employee: EmployeeId,
        kind: &str,
        monthly: &str,
        start: &str,
    ) -> TaxDeductionId {
        let mut record = TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: employee,
            kind: kind.to_string(),
            amount_cents: yuan(monthly),
            start_month: tax(start),
            end_month: None,
            note: String::new(),
            voided: false,
        };
        repo::pay::insert_tax_deduction(self.conn(), &mut record, AT, BY).expect("写扣除记录");
        record.id
    }

    /// 作废一条扣除记录。
    fn void_deduction(&self, id: TaxDeductionId) {
        repo::pay::void_tax_deduction(self.conn(), id, AT, BY).expect("作废扣除记录");
    }

    /// 录一条期初累计数（纳税年度取截至月份的那一年）；`amounts` 是（收入、专项扣除、其他扣除、税额），以元为单位给。
    fn opening(
        &self,
        employee: EmployeeId,
        amounts: (&str, &str, &str, &str),
        months: u32,
        as_of: &str,
    ) {
        let (income, special, extra, paid) = amounts;
        let mut record = TaxOpening {
            id: TaxOpeningId(0),
            employee_id: employee,
            tax_year: tax(as_of).tax_year(),
            as_of_month: tax(as_of),
            cumulative_income_cents: yuan(income),
            cumulative_special_deduction_cents: yuan(special),
            cumulative_extra_deduction_cents: yuan(extra),
            cumulative_tax_cents: yuan(paid),
            months_employed: months,
            source: "typed".to_string(),
            note: String::new(),
        };
        repo::pay::insert_tax_opening(self.conn(), &mut record, AT, BY).expect("写期初累计数");
    }

    /// 登记一版参数。
    fn rule(&self, key: &str, effective: &str, value: &str) -> PayRuleId {
        let mut rule = PayRule {
            id: PayRuleId(0),
            rule_key: key.to_string(),
            effective_from: ym(effective),
            value_text: value.to_string(),
            note: String::new(),
            voided: false,
        };
        repo::pay::insert_pay_rule(self.conn(), &mut rule, AT, BY).expect("写参数");
        rule.id
    }

    /// 把计算要用的参数按参考值各登一版（没有参考值的不登）。
    fn seed_rules(&self, effective: &str) {
        for spec in pay_rule::RULES {
            if let Some(value) = pay_rule::default_value(spec.key)
                && !value.is_empty()
            {
                self.rule(spec.key, effective, value);
            }
        }
    }

    /// 作废某个键在 `effective` 生效的那一版参数。
    fn void_rule(&self, key: &str, effective: &str) {
        let id = repo::pay::pay_rules(self.conn())
            .expect("读参数")
            .into_iter()
            .find(|rule| rule.rule_key == key && rule.effective_from == ym(effective))
            .expect("有这一版")
            .id;
        repo::pay::void_pay_rule(self.conn(), id, AT, BY).expect("作废参数");
    }

    /// 新建一个编辑中的工资月份：计划发放日期是税款所属期的 10 日。
    fn period(&self, month: &str, tax_period: &str) -> PayPeriod {
        let period_tax = tax(tax_period);
        let mut period = PayPeriod {
            id: PayPeriodId(0),
            month: pay(month),
            planned_pay_date: add_days(period_tax.first_day().expect("月初"), 9).expect("发放日期"),
            actual_pay_date: None,
            tax_period: period_tax,
            status: PeriodStatus::Open,
            void_reason: String::new(),
            voided_at: String::new(),
            voided_by: String::new(),
            calculated_at: None,
            calculated_by: String::new(),
            rule_versions_json: String::new(),
            closed_at: String::new(),
            closed_by: String::new(),
            close_note: String::new(),
        };
        repo::pay::insert_pay_period(self.conn(), &mut period, AT, BY).expect("写工资月份");
        period
    }

    /// 已建好的工资月份的编号。
    fn period_id(&self, month: &str) -> PayPeriodId {
        period_by_month(self.conn(), pay(month)).expect("取月份").id
    }

    /// 给月份加一名名单成员（按规则带出；不计发的写原因"借调"）。
    fn member(
        &self,
        period: PayPeriodId,
        employee: EmployeeId,
        method: PayMethod,
        included: bool,
    ) -> PayMemberId {
        let mut member = PayMember {
            id: PayMemberId(0),
            period_id: period,
            employee_id: employee,
            pay_method: method,
            included,
            off_reason: if included {
                String::new()
            } else {
                "secondment".to_string()
            },
            off_note: String::new(),
            joined_by: JoinSource::Rule,
            active: true,
            department_id: None,
            agent_tax_cents: None,
            agent_tax_at: String::new(),
            agent_tax_by: String::new(),
            agent_tax_source: String::new(),
            negative_note: String::new(),
        };
        repo::pay::insert_pay_member(self.conn(), &mut member, AT, BY).expect("写名单");
        member.id
    }

    /// 给名单成员写一格；金额以元为单位给。
    fn entry(
        &self,
        member: PayMemberId,
        code: &str,
        amount: Option<&str>,
        origin: EntryOrigin,
        text: &str,
    ) -> PayEntryId {
        let mut entry = PayEntry {
            id: PayEntryId(0),
            member_id: member,
            item_id: self.item(code).id,
            amount_cents: amount.map(yuan),
            system_cents: None,
            text_value: text.to_string(),
            origin,
        };
        repo::pay::insert_pay_entry(self.conn(), &mut entry, AT, BY).expect("写格子");
        entry.id
    }

    /// 手工项（金额以元为单位给）。
    fn manual(&self, member: PayMemberId, code: &str, amount: &str) -> PayEntryId {
        self.entry(member, code, Some(amount), EntryOrigin::Manual, "")
    }

    /// 给名单成员录扣缴端税额（以元为单位给）。
    fn agent_tax(&self, member: PayMemberId, amount: &str) {
        let mut record = repo::pay::pay_member(self.conn(), member)
            .expect("读名单行")
            .expect("名单行在");
        record.agent_tax_cents = Some(yuan(amount));
        record.agent_tax_at = AT.to_string();
        record.agent_tax_by = BY.to_string();
        record.agent_tax_source = "typed".to_string();
        repo::pay::update_pay_member(self.conn(), &record, AT, BY).expect("录扣缴端税额");
    }

    /// 在编辑中的月份上给某人登记一笔税款差额（以元为单位给；正数是退还多扣的、负数是补收少扣的），关联原月份 `origin`。
    fn tax_difference(
        &self,
        period: PayPeriodId,
        employee: EmployeeId,
        origin: PayPeriodId,
        amount: &str,
    ) -> PayAdjustmentId {
        let cents = yuan(amount);
        let mut record = PayAdjustment {
            id: PayAdjustmentId(0),
            period_id: period,
            employee_id: employee,
            kind: AdjustmentKind::TaxDifference,
            amount_cents: cents,
            tax_method: TaxMethod::None,
            category: Some(if cents >= 0 {
                NoTaxCategory::RefundTax
            } else {
                NoTaxCategory::CollectTax
            }),
            in_gross: false,
            in_union_base: false,
            reason: "测试：扣缴端更正了申报（编造）".to_string(),
            origin_period_id: Some(origin),
            auto: false,
            voided: false,
        };
        repo::pay::insert_pay_adjustment(self.conn(), &mut record, AT, BY).expect("写税款差额");
        record.id
    }

    /// 作废一笔税款差额。
    fn void_adjustment(&self, id: PayAdjustmentId) {
        repo::pay::void_pay_adjustment(self.conn(), id, AT, BY).expect("作废税款差额");
    }

    /// 现加一个"其他扣除"的手工项（企业年金）。
    fn add_annuity_item(&self) {
        let mut item = PayItem {
            id: PayItemId(0),
            code: ANNUITY.to_string(),
            name: "企业年金（测试）".to_string(),
            kind: PayItemKind::Deduction,
            source: PaySource::Manual,
            formula: None,
            in_gross: false,
            in_social_total: false,
            tax_attribute: TaxAttribute::OtherDeduction,
            in_union_base: false,
            rounding: Rounding::Cent,
            export_column: String::new(),
            export_header: String::new(),
            sort_order: 900,
            status: ItemStatus::Active,
            builtin: false,
            note: String::new(),
        };
        repo::pay::insert_pay_item(self.conn(), &mut item, AT, BY).expect("加工资项目");
    }

    /// 某人的离职记录。
    fn departure(&self, employee: EmployeeId, leave: &str) {
        let mut departure = Departure {
            id: RecordId(0),
            employee_id: employee,
            leave_date: day(leave),
            reason: String::new(),
            severance_note: String::new(),
            severance_amount_cents: None,
            voided: false,
        };
        repo::records::insert_departure(self.conn(), &mut departure, AT, BY).expect("写离职记录");
    }

    /// 某人的复职履历。
    fn rehire(&self, employee: EmployeeId, effective: &str) {
        let mut change = EmploymentChange {
            id: RecordId(0),
            employee_id: employee,
            change_type: codes::change_type::REHIRE.to_string(),
            effective_date: day(effective),
            before: ChangeFields::default(),
            after: ChangeFields::default(),
            before_ref: None,
            after_ref: None,
            reason: String::new(),
            operator: BY.to_string(),
            created_at: String::new(),
            voided: false,
            voided_at: String::new(),
            voided_by: String::new(),
            void_reason: String::new(),
        };
        repo::records::insert_change(self.conn(), &mut change, AT).expect("写复职履历");
    }

    /// 按封账的顺序把一个编辑中的月份封掉：装配 → 整月计算 → 写公式格 → 一人一行快照（含不计发的人）→ 改成已封账。
    /// 返回封好的月份记录。
    fn close(&mut self, month: &str, closed_at: &str) -> PayPeriod {
        let mut period = period_by_month(self.conn(), pay(month)).expect("取月份");
        assert_eq!(period.status, PeriodStatus::Open, "只有编辑中的月份能封账");
        let assembled = self.assemble(month);
        assert!(
            assembled.skipped.is_empty(),
            "封账前不能有人被跳过：{:?}",
            assembled.skipped
        );
        let output = payroll_run::calculate(&assembled.input).expect("整月算得出来");
        assert!(
            output.problems.is_empty(),
            "封账前不能有人算不出来：{:?}",
            output.problems
        );
        let tx = self.storage.transaction().expect("事务");
        let calculated: Vec<&PayItem> = assembled
            .input
            .items
            .iter()
            .filter(|item| {
                item.status == ItemStatus::Active
                    && matches!(item.source, PaySource::Formula | PaySource::Standard)
            })
            .collect();
        for (index, line) in output.lines.iter().enumerate() {
            let member_id = assembled.member_ids[index];
            for item in &calculated {
                let cents = line.amounts.get(&item.code).copied();
                repo::pay::upsert_pay_entries(
                    &tx,
                    &[PayEntry {
                        id: PayEntryId(0),
                        member_id,
                        item_id: item.id,
                        amount_cents: cents,
                        system_cents: cents,
                        text_value: String::new(),
                        origin: EntryOrigin::Calculated,
                    }],
                    AT,
                    BY,
                )
                .expect("写公式格");
            }
            let mut input = assembled.input.clone();
            input.employees = vec![assembled.input.employees[index].clone()];
            let document = SnapshotDoc {
                format: snapshot::SNAPSHOT_FORMAT,
                input,
            };
            let mut snapshot = PaySnapshot {
                id: SnapshotId(0),
                period_id: period.id,
                employee_id: line.employee_id,
                document_json: snapshot::encode(&document).expect("编码快照"),
                result_json: serde_json::to_string(line).expect("结果写成 JSON"),
                appendix_json: "[]".to_string(),
                taken_at: closed_at.to_string(),
                taken_by: BY.to_string(),
            };
            repo::pay::insert_pay_snapshot(&tx, &mut snapshot).expect("写快照");
        }
        period.status = PeriodStatus::Closed;
        period.closed_at = closed_at.to_string();
        period.closed_by = BY.to_string();
        repo::pay::update_pay_period(&tx, &period, AT, BY).expect("封账");
        tx.commit().expect("提交");
        period
    }

    /// 作废一个编辑中的月份（它上面已经登记的补差记录留着不动）。
    fn void_period(&mut self, month: &str) -> PayPeriod {
        let mut period = period_by_month(self.conn(), pay(month)).expect("取月份");
        assert_eq!(period.status, PeriodStatus::Open);
        period.status = PeriodStatus::Voided;
        period.void_reason = "测试：误建（编造）".to_string();
        period.voided_at = AT.to_string();
        period.voided_by = BY.to_string();
        repo::pay::update_pay_period(self.conn(), &period, AT, BY).expect("作废月份");
        period
    }

    fn assemble(&self, month: &str) -> Assembled {
        let period = period_by_month(self.conn(), pay(month)).expect("取月份");
        assemble_readonly(self.conn(), &period).expect("装配")
    }

    /// 某人在某个月份存下的 R（生效的数，单位"分"）。
    fn stored_tax(&self, member: PayMemberId) -> i64 {
        let item = self.item(pay_item::INCOME_TAX);
        repo::pay::pay_entries_of(self.conn(), member)
            .expect("读格子")
            .into_iter()
            .find(|entry| entry.item_id == item.id)
            .and_then(|entry| entry.amount_cents)
            .expect("有 R")
    }
}

/// 装配结果里某个人的那一项。
fn person<'a>(assembled: &'a Assembled, employee_no: &str) -> &'a EmployeePayInput {
    assembled
        .input
        .employees
        .iter()
        .find(|employee| employee.employee_no == employee_no)
        .unwrap_or_else(|| panic!("{employee_no} 不在输入里"))
}

/// 装配之后整月计算，要求人人都算得出来。
fn calculate_of(assembled: &Assembled) -> payroll_run::PeriodOutput {
    let output = payroll_run::calculate(&assembled.input).expect("整月算得出来");
    assert!(
        output.problems.is_empty(),
        "不该有人算不出来：{:?}",
        output.problems
    );
    output
}

/// 某人按现在装配出的输入算出来的 R（单位"分"）。
fn tax_of(assembled: &Assembled, employee_no: &str) -> i64 {
    let employee = person(assembled, employee_no);
    let index = assembled
        .input
        .employees
        .iter()
        .position(|other| other.employee_id == employee.employee_id)
        .expect("在输入里");
    calculate_of(assembled).lines[index]
        .amounts
        .get(pay_item::INCOME_TAX)
        .copied()
        .expect("有 R")
}

/// 一份累计数（金额以元为单位给）。
fn history(income: &str, special: &str, extra: &str, paid: &str, months: u32) -> TaxHistory {
    TaxHistory {
        income_cents: yuan(income),
        special_deduction_cents: yuan(special),
        extra_deduction_cents: yuan(extra),
        tax_paid_cents: yuan(paid),
        months_employed: months,
    }
}

/// 一笔的三项（金额以元为单位给）。
fn amounts(income: &str, special: &str, extra: &str) -> TaxPeriodAmounts {
    TaxPeriodAmounts {
        income_cents: yuan(income),
        special_deduction_cents: yuan(special),
        extra_deduction_cents: yuan(extra),
    }
}

fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        other => panic!("应当是给使用者看的一句话，实际是 {other:?}"),
    }
}

/// 建一个"测试甲一个人、一个月份"的最小场景：参数按参考值，甲年薪制、代扣养老 2,000.00，在名单里计发。
/// 返回甲的编号和这个月份。
fn one_person(f: &Fixture, month: &str, tax_period: &str) -> (EmployeeId, PayPeriod, PayMemberId) {
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    let period = f.period(month, tax_period);
    let member = f.member(period.id, jia, PayMethod::Annual, true);
    f.manual(member, pay_item::SOCIAL_PENSION, "2,000");
    (jia, period, member)
}

// ---------- 装配出 PeriodInput ----------

/// 两个人（年薪制、固定月金额）装配出的输入逐字段核对（总纲 WP9 的验收）。
#[test]
fn assemble_builds_the_input_of_two_people_field_by_field() {
    let f = Fixture::new("pay_input_fields");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    let yi = f.employee("T0002", "测试乙", "2020-03-01");
    let jia_standard = f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    let yi_standard = f.standard(yi, PayMethod::Monthly, "2026-09", "5,000.00");
    f.period("2027-01", "2027-01");
    let period = f.period_id("2027-01");
    let jia_member = f.member(period, jia, PayMethod::Annual, true);
    let yi_member = f.member(period, yi, PayMethod::Monthly, true);
    f.manual(jia_member, pay_item::ATTENDANCE_DEDUCTION, "200");
    f.entry(
        jia_member,
        pay_item::REMARK,
        None,
        EntryOrigin::Manual,
        "测试备注（编造）",
    );
    f.manual(yi_member, pay_item::SOCIAL_PENSION, "400");

    let assembled = f.assemble("2027-01");

    assert_eq!(assembled.input.month, pay("2027-01"));
    assert_eq!(assembled.input.tax_period, tax("2027-01"));
    // 工资项目：预置的全部 25 个，按显示顺序
    let codes_in_order: Vec<&str> = assembled
        .input
        .items
        .iter()
        .map(|item| item.code.as_str())
        .collect();
    assert_eq!(codes_in_order, pay_item::PRESET.to_vec());
    // 参数：计算要用到的键各一版，都是参考值；发薪日两项和扣除标准不在里面；法定节假日没有参考值、这里没登记，
    // 所以也不在输入里（领域层把"没有版本"当成空清单，总纲 3.3）
    let mut rule_keys: Vec<&str> = assembled
        .input
        .rules
        .iter()
        .map(|rule| rule.rule_key.as_str())
        .collect();
    rule_keys.sort_unstable();
    let mut expected_keys: Vec<&str> = pay_rule::RULES
        .iter()
        .map(|spec| spec.key)
        .filter(|key| {
            !matches!(
                *key,
                keys::PAY_DAY | keys::PAY_MONTH_LAG | keys::DEDUCTION_STANDARDS | keys::HOLIDAYS
            )
        })
        .collect();
    expected_keys.sort_unstable();
    assert_eq!(rule_keys, expected_keys);
    let fixed = assembled
        .input
        .rules
        .iter()
        .find(|rule| rule.rule_key == keys::FIXED_RATIO)
        .expect("有固定工资比例");
    assert_eq!(fixed.value_text, "0.40");
    assert_eq!(fixed.effective_from, ym("2026-01"));
    assert!(!fixed.voided);

    assert_eq!(assembled.member_ids, vec![jia_member, yi_member]);
    assert!(assembled.skipped.is_empty(), "{:?}", assembled.skipped);
    assert!(assembled.split_employment.is_empty());
    assert_eq!(assembled.input.employees.len(), 2);

    let jia_input = person(&assembled, "T0001");
    assert_eq!(jia_input.employee_id, jia);
    assert_eq!(jia_input.employee_no, "T0001");
    assert_eq!(jia_input.name, "测试甲");
    assert_eq!(jia_input.department_name, "", "名单行上没有部门");
    assert_eq!(jia_input.member_id, Some(jia_member));
    assert_eq!(jia_input.pay_method, PayMethod::Annual);
    assert!(jia_input.included);
    assert_eq!(
        jia_input.standard,
        Some(payroll_run::StandardRef {
            id: jia_standard.0,
            effective_from: ym("2026-01"),
            amount_cents: JIA_ANNUAL,
        })
    );
    assert_eq!(jia_input.employed, None, "整月在职不折算");
    assert_eq!(
        jia_input.manual,
        vec![(
            pay_item::ATTENDANCE_DEDUCTION.to_string(),
            Some(yuan("200.00"))
        )]
    );
    assert_eq!(
        jia_input.texts,
        vec![(pay_item::REMARK.to_string(), "测试备注（编造）".to_string())]
    );
    assert!(jia_input.adjustments.is_empty());
    assert!(jia_input.overrides.is_empty());
    // 纳税年度的第一个月、没有任何以前的月份：个税上下文是"从零起算、本笔认领本期"
    assert_eq!(jia_input.tax.history, TaxHistory::default());
    assert_eq!(jia_input.tax.sibling, None);
    assert_eq!(jia_input.tax.already_withheld_cents, 0);
    assert!(jia_input.tax.claims_month);
    assert_eq!(jia_input.tax.extra_deduction_cents, 0);
    assert_eq!(jia_input.tax.agent_tax_cents, None);

    let yi_input = person(&assembled, "T0002");
    assert_eq!(yi_input.employee_id, yi);
    assert_eq!(yi_input.pay_method, PayMethod::Monthly);
    assert_eq!(yi_input.member_id, Some(yi_member));
    assert_eq!(
        yi_input.standard,
        Some(payroll_run::StandardRef {
            id: yi_standard.0,
            effective_from: ym("2026-09"),
            amount_cents: yuan("5,000.00"),
        })
    );
    assert_eq!(
        yi_input.manual,
        vec![(pay_item::SOCIAL_PENSION.to_string(), Some(yuan("400.00")))]
    );
    assert!(yi_input.texts.is_empty());
    assert_eq!(yi_input.tax.history, TaxHistory::default());

    // 装出来的输入算得出数：甲固定工资 6,000.00、预发绩效 2,700.00、应发 8,500.00；乙固定发放额 5,000.00
    let output = calculate_of(&assembled);
    let line = &output.lines[0];
    assert_eq!(line.amounts[pay_item::ANNUAL_SALARY], JIA_ANNUAL);
    assert_eq!(line.amounts[pay_item::FIXED_WAGE], yuan("6,000.00"));
    assert_eq!(
        line.amounts[pay_item::ADVANCE_PERFORMANCE],
        yuan("2,700.00")
    );
    assert_eq!(line.amounts[pay_item::GROSS_PAY], yuan("8,500.00"));
    assert_eq!(line.texts[pay_item::REMARK], "测试备注（编造）");
    let line = &output.lines[1];
    assert_eq!(line.amounts[pay_item::FIXED_AMOUNT], yuan("5,000.00"));
    assert!(!line.amounts.contains_key(pay_item::ANNUAL_SALARY));
}

/// 1 月发放的 12 月工资表：工资规则取 12 月（含）之前生效的那一版，个税参数取 1 月的那一版（二期方案 5.8）；
/// 缺参数不在装配时报，留给整月计算。
#[test]
fn assemble_picks_each_rule_version_by_its_own_month_kind() {
    let f = Fixture::new("pay_input_rule_versions");
    f.seed_rules("2026-11");
    // 工资比例在 12 月、1 月换了新版（12 月那版登记错了、已作废）；减除费用 1 月换了新版
    f.rule(keys::FIXED_RATIO, "2026-12", "0.50");
    f.rule(keys::FIXED_RATIO, "2027-01", "0.45");
    f.rule(keys::BASIC_DEDUCTION, "2027-01", "6000.00");
    f.void_rule(keys::FIXED_RATIO, "2026-12");
    // 发薪日两项不参与计算；法定节假日没有参考值，登记一版空清单，它会按工资月份取版本进输入
    f.rule(keys::PAY_DAY, "2026-11", "15");
    f.rule(keys::PAY_MONTH_LAG, "2026-11", "1");
    f.rule(keys::HOLIDAYS, "2026-12", "[]");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.period("2026-12", "2027-01");
    let member = f.member(f.period_id("2026-12"), jia, PayMethod::Annual, true);
    f.manual(member, pay_item::SOCIAL_PENSION, "2,000");

    let assembled = f.assemble("2026-12");

    let rule_of = |key: &str| {
        assembled
            .input
            .rules
            .iter()
            .find(|rule| rule.rule_key == key)
            .unwrap_or_else(|| panic!("输入里应当有 {key}"))
    };
    // 工资规则按工资月份 2026-12 取：12 月那版已作废，取到 11 月的旧版
    let fixed = rule_of(keys::FIXED_RATIO);
    assert_eq!(fixed.value_text, "0.40");
    assert_eq!(fixed.effective_from, ym("2026-11"));
    // 个税参数按税款所属期 2027-01 取：1 月的新版
    let basic = rule_of(keys::BASIC_DEDUCTION);
    assert_eq!(basic.value_text, "6000.00");
    assert_eq!(basic.effective_from, ym("2027-01"));
    let holidays = rule_of(keys::HOLIDAYS);
    assert_eq!(holidays.value_text, "[]");
    assert_eq!(holidays.effective_from, ym("2026-12"));
    assert!(
        assembled.input.rules.iter().all(|rule| !matches!(
            rule.rule_key.as_str(),
            keys::PAY_DAY | keys::PAY_MONTH_LAG | keys::DEDUCTION_STANDARDS
        )),
        "发薪日两项和扣除标准不进输入"
    );

    // 缺参数不在装配时报：工会经费比例仅有的一版作废了，装配照样成功，整月计算报"还没有设置"
    let missing = Fixture::new("pay_input_rule_missing");
    missing.seed_rules("2026-01");
    missing.void_rule(keys::UNION_RATIO, "2026-01");
    let someone = missing.employee("T0009", "测试壬", "2015-07-01");
    missing.standard(someone, PayMethod::Annual, "2026-01", "180,000.00");
    missing.period("2027-01", "2027-01");
    let someone_member = missing.member(
        missing.period_id("2027-01"),
        someone,
        PayMethod::Annual,
        true,
    );
    missing.manual(someone_member, pay_item::SOCIAL_PENSION, "2,000");
    let assembled = missing.assemble("2027-01");
    assert!(assembled.skipped.is_empty());
    let error = payroll_run::calculate(&assembled.input)
        .expect_err("缺参数时整月算不出来")
        .message;
    assert!(
        error.contains("还没有设置「工会经费比例」"),
        "文字来自领域层：{error}"
    );
}

// ---------- 个税的累计数 ----------

/// 期初累计数加之后两个已封账的税款所属期：`history` 五项不多加、不少加；其他扣除里来自扣除记录的部分按"应扣"算，
/// 手工的"其他扣除"项取快照；期初数覆盖到的那一期和上一年度的月份都不再加。
#[test]
fn history_is_the_opening_plus_every_closed_month_after_it() {
    let mut f = Fixture::new("pay_input_history");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");

    // 上一年 12 月（税款所属期 2026-12）封过账：年度不同，不进本年的累计
    let dec = f.period("2026-12", "2026-12");
    let dec_member = f.member(dec.id, jia, PayMethod::Annual, true);
    f.manual(dec_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2026-12", "2027-01-08 10:00:00");

    // 期初累计数截至 2027-01（含）：收入 50,000.00、专项扣除 2,000.00、其他扣除 1,000.00、税额 1,680.00、任职 1 个月
    // （税额按这一个月算：(50,000 − 2,000 − 1,000 − 5,000) × 10% − 2,520 = 1,680.00）
    f.opening(
        jia,
        ("50,000.00", "2,000.00", "1,000.00", "1,680.00"),
        1,
        "2027-01",
    );
    // 一条每月 1,000.00 的扣除，起始 2027-02
    f.deduction(jia, "child_education", "1,000.00", "2027-02");

    // 2027-02 封账
    let feb = f.period("2027-02", "2027-02");
    let feb_member = f.member(feb.id, jia, PayMethod::Annual, true);
    f.manual(feb_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-02", "2027-03-08 10:00:00");

    // 2027-03：多一格手工的"其他扣除"（企业年金 200.00），封账
    f.add_annuity_item();
    let mar = f.period("2027-03", "2027-03");
    let mar_member = f.member(mar.id, jia, PayMethod::Annual, true);
    f.manual(mar_member, pay_item::SOCIAL_PENSION, "2,000");
    f.manual(mar_member, ANNUITY, "200");
    f.close("2027-03", "2027-04-08 10:00:00");
    // 封账时存下的 R（手算）。02 月：58,700 − 4,000 − 2,000 − 10,000（两个月）= 42,700 → × 10% − 2,520 = 1,750，
    // 减期初的 1,680 得 70.00；03 月：67,400 − 6,000 − 3,200 − 15,000（三个月）= 43,200 → 4,320 − 2,520 = 1,800，减以前各期 1,750 得 50.00
    assert_eq!(f.stored_tax(feb_member), yuan("70.00"));
    assert_eq!(f.stored_tax(mar_member), yuan("50.00"));

    f.period("2027-04", "2027-04");
    f.member(f.period_id("2027-04"), jia, PayMethod::Annual, true);

    let assembled = f.assemble("2027-04");
    let jia_input = person(&assembled, "T0001");
    let history = &jia_input.tax.history;
    // 收入：期初 50,000.00 + 两个月各 8,700.00
    assert_eq!(history.income_cents, yuan("50,000.00") + 2 * JIA_GROSS);
    // 专项扣除：期初 2,000.00 + 两个月各 2,000.00
    assert_eq!(
        history.special_deduction_cents,
        yuan("2,000.00") + 2 * PENSION
    );
    // 其他扣除：期初 1,000.00 + 扣除记录在 02、03 两期各应扣 1,000.00 + 03 月快照里手工的 200.00
    assert_eq!(
        history.extra_deduction_cents,
        yuan("1,000.00") + 2 * yuan("1,000.00") + yuan("200.00")
    );
    // 已预扣税额：期初 1,680.00 + 02 月 70.00 + 03 月 50.00
    assert_eq!(
        history.tax_paid_cents,
        yuan("1,680.00") + yuan("70.00") + yuan("50.00")
    );
    // 任职受雇月份数：期初 1 个月 + 02、03 两期
    assert_eq!(history.months_employed, 3);
    assert_eq!(jia_input.tax.sibling, None);
    assert!(jia_input.tax.claims_month);
    // 本期的应扣月合计 1,000.00
    assert_eq!(jia_input.tax.extra_deduction_cents, yuan("1,000.00"));
}

/// 跨年：上一年 12 月税款所属期的月份不进本年的累计，本年第一期从零起算。
#[test]
fn history_starts_from_zero_in_the_first_tax_period_of_the_year() {
    let mut f = Fixture::new("pay_input_new_year");
    let (jia, _dec, _dec_member) = one_person(&f, "2026-12", "2026-12");
    f.close("2026-12", "2027-01-08 10:00:00");
    // 上一年度的期初累计数还在库里，本年不采用
    f.opening(jia, ("9,000.00", "200.00", "0.00", "300.00"), 11, "2026-11");
    // 上一年 10 月起的扣除，本年 1 月照样应扣（按记录算，不按累计）
    f.deduction(jia, "housing_loan", "1,000.00", "2026-10");
    f.period("2027-01", "2027-01");
    f.member(f.period_id("2027-01"), jia, PayMethod::Annual, true);

    let assembled = f.assemble("2027-01");
    let jia_input = person(&assembled, "T0001");
    assert_eq!(
        jia_input.tax.history,
        TaxHistory::default(),
        "本年第一期全零"
    );
    assert!(jia_input.tax.claims_month);
    assert_eq!(
        jia_input.tax.extra_deduction_cents,
        yuan("1,000.00"),
        "本期的应扣照算"
    );
    // 整月计算不报"累计数应当从零起算"
    calculate_of(&assembled);
}

/// 同一税款所属期两份工资表：后一笔的 `sibling`、`already_withheld_cents`、`claims_month = false`，`months_employed` 多一个月，
/// 前一笔的数不进 `history`。
#[test]
fn a_sibling_in_the_same_tax_period_feeds_sibling_already_withheld_and_claims_month() {
    let mut f = Fixture::new("pay_input_sibling");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    // 1 月工资在 2 月发（税款所属期 2027-02），已封账
    let first = f.period("2027-01", "2027-02");
    let first_member = f.member(first.id, jia, PayMethod::Annual, true);
    f.manual(first_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-01", "2027-02-10 09:00:00");
    // 手算第一笔：1 个月、应发 8,700.00、专项扣除 2,000.00 → 应纳税所得额 1,700.00 × 3% = 51.00
    assert_eq!(f.stored_tax(first_member), yuan("51.00"));
    // 另一份也在 2027-02 发：工资月份 2027-02，编辑中
    let second = f.period("2027-02", "2027-02");
    let second_member = f.member(second.id, jia, PayMethod::Annual, true);
    f.manual(second_member, pay_item::SOCIAL_PENSION, "2,000");

    let assembled = f.assemble("2027-02");
    let jia_input = person(&assembled, "T0001");
    assert_eq!(
        jia_input.tax.sibling,
        Some(amounts("8,700.00", "2,000.00", "0.00"))
    );
    assert_eq!(jia_input.tax.already_withheld_cents, yuan("51.00"));
    assert!(!jia_input.tax.claims_month);
    // history 严格是本期之前的数：金额全零，任职受雇月份数含前一笔已经认领的那一个月
    assert_eq!(
        jia_input.tax.history,
        history("0.00", "0.00", "0.00", "0.00", 1)
    );
    // 第二笔的税：合并 17,400.00 − 4,000.00 − 5,000.00（只计一个月）= 8,400.00 × 3% = 252.00 − 51.00 = 201.00
    assert_eq!(tax_of(&assembled, "T0001"), yuan("201.00"));
}

/// 同期的前一笔计发、当时认领了 5,000.00，应扣没变：后一笔认领 0，`sibling` 的其他扣除里带着那 5,000.00（加手工的"其他扣除"项）；
/// 两笔认领的合计恰好是应扣月合计。
#[test]
fn a_sibling_payment_carries_the_deduction_it_actually_claimed() {
    let mut f = Fixture::new("pay_input_sibling_claimed");
    f.seed_rules("2026-01");
    f.add_annuity_item();
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.deduction(jia, "elderly_support", "5,000.00", "2027-01");
    let first = f.period("2027-01", "2027-02");
    let first_member = f.member(first.id, jia, PayMethod::Annual, true);
    f.manual(first_member, pay_item::SOCIAL_PENSION, "2,000");
    f.manual(first_member, ANNUITY, "300");
    f.close("2027-01", "2027-02-10 09:00:00");
    f.period("2027-02", "2027-02");
    f.member(f.period_id("2027-02"), jia, PayMethod::Annual, true);

    let assembled = f.assemble("2027-02");
    let jia_input = person(&assembled, "T0001");
    assert_eq!(
        jia_input.tax.extra_deduction_cents, 0,
        "前一笔已经认领过，不再认领"
    );
    // 5,000.00（前一笔实际认领的）+ 300.00（前一笔手工的企业年金）
    assert_eq!(
        jia_input.tax.sibling,
        Some(amounts("8,700.00", "2,000.00", "5,300.00"))
    );
    let doc = snapshot::decode(
        &repo::pay::pay_snapshot(f.conn(), first.id, jia)
            .expect("读快照")
            .expect("有快照")
            .document_json,
    )
    .expect("解码快照");
    assert_eq!(
        doc.input.employees[0].tax.extra_deduction_cents,
        yuan("5,000.00")
    );
}

/// 同一税款所属期两份工资表都封账、都计发：算下一期时 `history.months_employed` 是 1，加上本期认领的一个月是 2，不是 3。
#[test]
fn months_are_counted_per_tax_period_not_per_pay_month() {
    let mut f = Fixture::new("pay_input_months");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    let first = f.period("2027-01", "2027-02");
    let first_member = f.member(first.id, jia, PayMethod::Annual, true);
    f.manual(first_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-01", "2027-02-10 09:00:00");
    let second = f.period("2027-02", "2027-02");
    let second_member = f.member(second.id, jia, PayMethod::Annual, true);
    f.manual(second_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-02", "2027-02-25 09:00:00");
    // 两笔的税：51.00 和 201.00（见上面两个测试的手算）
    assert_eq!(f.stored_tax(first_member), yuan("51.00"));
    assert_eq!(f.stored_tax(second_member), yuan("201.00"));
    let third = f.period("2027-03", "2027-03");
    let third_member = f.member(third.id, jia, PayMethod::Annual, true);
    f.manual(third_member, pay_item::SOCIAL_PENSION, "2,000");

    let assembled = f.assemble("2027-03");
    let jia_input = person(&assembled, "T0001");
    assert_eq!(
        jia_input.tax.history.months_employed, 1,
        "一个税款所属期只算一个月"
    );
    assert_eq!(
        jia_input.tax.history.income_cents,
        2 * JIA_GROSS,
        "两笔的收入都进累计"
    );
    assert_eq!(jia_input.tax.history.special_deduction_cents, 2 * PENSION);
    assert_eq!(
        jia_input.tax.history.tax_paid_cents,
        yuan("51.00") + yuan("201.00")
    );
    assert!(jia_input.tax.claims_month);
    // 第三期：累计 26,100.00 − 6,000.00 − 10,000.00（两个月）= 10,100.00 × 3% = 303.00 − 252.00 = 51.00；
    // 要是月份错成 3，减除费用 15,000.00，这一期的税就是 0
    assert_eq!(tax_of(&assembled, "T0001"), yuan("51.00"));
}

/// 同期的前一笔里某在名单里但不计发：本期 `sibling` 是 `Some`（三项全 0）、`already_withheld_cents = 0`、`claims_month = false`、
/// `months_employed` 多 1，本笔的 `extra_deduction_cents` = 应扣月合计；前一笔自己的快照输入里 `tax` 是零；
/// `calculate` 不报"没有认领本期的减除费用"。
#[test]
fn an_earlier_same_period_month_where_the_person_is_not_paid_still_claims_the_month() {
    let mut f = Fixture::new("pay_input_sibling_unpaid");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.deduction(jia, "child_education", "1,000.00", "2027-01");
    let first = f.period("2027-01", "2027-02");
    f.member(first.id, jia, PayMethod::Annual, false);
    f.close("2027-01", "2027-02-10 09:00:00");
    let second = f.period("2027-02", "2027-02");
    let second_member = f.member(second.id, jia, PayMethod::Annual, true);
    f.manual(second_member, pay_item::SOCIAL_PENSION, "2,000");

    // 前一笔自己的快照输入里 tax 是零（不计发的人装配成零）
    let stored = repo::pay::pay_snapshot(f.conn(), first.id, jia)
        .expect("读快照")
        .expect("有不计发的人的快照");
    let doc = snapshot::decode(&stored.document_json).expect("解码快照");
    let that = &doc.input.employees[0];
    assert!(!that.included);
    assert_eq!(that.tax.history, TaxHistory::default());
    assert_eq!(that.tax.sibling, None);
    assert_eq!(that.tax.already_withheld_cents, 0);
    assert!(that.tax.claims_month);
    assert_eq!(that.tax.extra_deduction_cents, 0);

    let assembled = f.assemble("2027-02");
    let jia_input = person(&assembled, "T0001");
    assert_eq!(jia_input.tax.sibling, Some(amounts("0.00", "0.00", "0.00")));
    assert_eq!(jia_input.tax.already_withheld_cents, 0);
    assert!(!jia_input.tax.claims_month);
    assert_eq!(
        jia_input.tax.history,
        history("0.00", "0.00", "0.00", "0.00", 1)
    );
    assert_eq!(
        jia_input.tax.extra_deduction_cents,
        yuan("1,000.00"),
        "前一笔没有真的认领，这一期的扣除额一分不少"
    );
    // 这一笔的税：8,700.00 − 2,000.00 − 1,000.00 − 5,000.00（前一笔已认领的那个月）= 700.00 × 3% = 21.00
    assert_eq!(tax_of(&assembled, "T0001"), yuan("21.00"));
}

/// 同期的前一笔封账之后才登记、起始月落在本期的扣除：后一笔的 `extra_deduction_cents` = 应扣月合计 − 前一笔快照里认领的数
/// （只数前几笔里这个人计发的那些）；前一笔认领得不少时是 0。
#[test]
fn a_deduction_starting_in_a_partly_closed_tax_period_is_claimed_by_the_open_payment() {
    let mut f = Fixture::new("pay_input_sibling_late");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    let yi = f.employee("T0002", "测试乙", "2020-03-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.standard(yi, PayMethod::Annual, "2026-01", "180,000.00");
    f.deduction(jia, "elderly_support", "5,000.00", "2027-01");
    f.deduction(yi, "elderly_support", "5,000.00", "2027-01");
    // 乙在前一笔封账之前就登记了第二条（起始月也在这一期）
    let yi_second = f.deduction(yi, "housing_loan", "1,000.00", "2027-02");
    let first = f.period("2027-01", "2027-02");
    f.member(first.id, jia, PayMethod::Annual, true);
    f.member(first.id, yi, PayMethod::Annual, true);
    f.close("2027-01", "2027-02-10 09:00:00");
    // 甲：封账之后才登记第二条，起始月落在本期
    f.deduction(jia, "housing_loan", "1,000.00", "2027-02");
    // 乙：封账之后把第二条作废了
    f.void_deduction(yi_second);
    f.period("2027-02", "2027-02");
    f.member(f.period_id("2027-02"), jia, PayMethod::Annual, true);
    f.member(f.period_id("2027-02"), yi, PayMethod::Annual, true);

    let assembled = f.assemble("2027-02");
    // 甲：应扣 6,000.00 − 前一笔认领的 5,000.00
    assert_eq!(
        person(&assembled, "T0001").tax.extra_deduction_cents,
        yuan("1,000.00")
    );
    // 乙：应扣 5,000.00 − 前一笔认领的 6,000.00 < 0 → 0（不往回扣，下一期按累计数自然扣回）
    assert_eq!(person(&assembled, "T0002").tax.extra_deduction_cents, 0);
}

/// 封账演练 ⑥（交付分册 5.3）：封账之后才登记、起始月落在已封账税款所属期的扣除，`history` 的其他扣除按"应扣"算
/// （不取快照当时记的数），本笔的 `extra_deduction_cents` 把前几笔少认领的补上；已封账月份的快照、存的格和复算都不变。
#[test]
fn a_deduction_entered_after_closing_is_caught_up_from_its_start_month() {
    let mut f = Fixture::new("pay_input_late_deduction");
    f.seed_rules("2026-01");
    // 一个固定月金额 30,000.00、代扣养老 2,000.00 的人：1 月的税 = (30,000 − 2,000 − 5,000) × 3% = 690.00
    let bing = f.employee("T0003", "测试丙", "2018-05-01");
    f.standard(bing, PayMethod::Monthly, "2026-01", "30,000.00");
    let jan = f.period("2027-01", "2027-01");
    let jan_member = f.member(jan.id, bing, PayMethod::Monthly, true);
    f.manual(jan_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-01", "2027-02-05 09:00:00");
    assert_eq!(f.stored_tax(jan_member), yuan("690.00"));
    f.period("2027-02", "2027-02");
    let feb_member = f.member(f.period_id("2027-02"), bing, PayMethod::Monthly, true);
    f.manual(feb_member, pay_item::SOCIAL_PENSION, "2,000");
    // 登记之前：2 月的税 = 60,000 − 4,000 − 10,000 = 46,000 × 10% − 2,520 − 690 = 1,390.00
    assert_eq!(tax_of(&f.assemble("2027-02"), "T0003"), yuan("1,390.00"));
    let document_before = repo::pay::pay_snapshot(f.conn(), jan.id, bing)
        .expect("读快照")
        .expect("有快照");
    let entries_before = repo::pay::pay_entries(f.conn(), jan.id).expect("读格子");

    // 封账之后登记一条每月 2,000.00 的子女教育，起始月 = 刚封账那个月的税款所属期
    f.deduction(bing, "child_education", "2,000.00", "2027-01");

    let assembled = f.assemble("2027-02");
    let bing_input = person(&assembled, "T0003");
    // 其他扣除：已封账那一期当时没扣，按记录现在应扣 2,000.00；本笔认领 2,000.00
    assert_eq!(
        bing_input.tax.history.extra_deduction_cents,
        yuan("2,000.00")
    );
    assert_eq!(bing_input.tax.extra_deduction_cents, yuan("2,000.00"));
    // 累计应纳税所得额少 4,000.00，这一档 10%：R 少 400.00（1,390.00 → 990.00）；只取快照里当时记的数就只少 200.00
    assert_eq!(tax_of(&assembled, "T0003"), yuan("990.00"));
    // 已封账月份的快照、存的格、复算都不变
    let document_after = repo::pay::pay_snapshot(f.conn(), jan.id, bing)
        .expect("读快照")
        .expect("有快照");
    assert_eq!(document_after, document_before);
    assert_eq!(
        repo::pay::pay_entries(f.conn(), jan.id).expect("读格子"),
        entries_before
    );
    let doc = snapshot::decode(&document_after.document_json).expect("解码快照");
    assert_eq!(
        doc.input.employees[0].tax.extra_deduction_cents, 0,
        "快照里当时没有认领"
    );
    let replay = snapshot::replay(
        &document_after.document_json,
        &snapshot::decode_result(&document_after.result_json).expect("解码结果"),
    )
    .expect("复算");
    assert!(replay.matched);
}

/// 挂在已封账月份上的税款差额（补充口径 C）：装配下一期时那个月的已预扣税额 = 存下的 R − 差额之和（退还多扣的正数让累计变小、
/// 补收少扣的负数让累计变大）；同期的前几笔照样更正 `already_withheld_cents`；作废那笔之后变回去；挂在已作废月份里的记录不算。
#[test]
fn tax_differences_on_a_closed_month_correct_the_tax_already_withheld() {
    let mut f = Fixture::new("pay_input_tax_difference");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    // 2027-01 封账，R = 51.00（8,700 − 2,000 − 5,000 = 1,700 × 3%）
    let jan = f.period("2027-01", "2027-01");
    let jan_member = f.member(jan.id, jia, PayMethod::Annual, true);
    f.manual(jan_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-01", "2027-02-05 09:00:00");
    assert_eq!(f.stored_tax(jan_member), yuan("51.00"));
    let feb = f.period("2027-02", "2027-02");
    f.member(feb.id, jia, PayMethod::Annual, true);

    // 没有差额：已预扣税额就是存下的 R
    assert_eq!(
        person(&f.assemble("2027-02"), "T0001")
            .tax
            .history
            .tax_paid_cents,
        yuan("51.00")
    );
    // 退还多扣的 12.00：累计变小
    let refund = f.tax_difference(feb.id, jia, jan.id, "12.00");
    assert_eq!(
        person(&f.assemble("2027-02"), "T0001")
            .tax
            .history
            .tax_paid_cents,
        yuan("39.00")
    );
    // 再补收少扣的 5.00：累计变大
    let collect = f.tax_difference(feb.id, jia, jan.id, "-5.00");
    assert_eq!(
        person(&f.assemble("2027-02"), "T0001")
            .tax
            .history
            .tax_paid_cents,
        yuan("44.00")
    );
    // 作废那笔退还的：变回去
    f.void_adjustment(refund);
    assert_eq!(
        person(&f.assemble("2027-02"), "T0001")
            .tax
            .history
            .tax_paid_cents,
        yuan("56.00")
    );
    // 挂在已作废月份里的记录不算
    let scrap = f.period("2027-03", "2027-03");
    f.tax_difference(scrap.id, jia, jan.id, "3.00");
    f.void_period("2027-03");
    assert_eq!(
        person(&f.assemble("2027-02"), "T0001")
            .tax
            .history
            .tax_paid_cents,
        yuan("56.00"),
        "挂在已作废月份里的税款差额不算"
    );
    f.void_adjustment(collect);

    // 同期的前几笔照样更正 already_withheld_cents：4 月工资 5 月发（已封账）、另一份 5 月发（工资月份 2027-05，编辑中）
    let first = f.period("2027-04", "2027-05");
    let first_member = f.member(first.id, jia, PayMethod::Annual, true);
    f.manual(first_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-04", "2027-05-10 09:00:00");
    // 手算：累计 (17,400 − 4,000 − 10,000) = 3,400 × 3% = 102.00 − 51.00 = 51.00
    assert_eq!(f.stored_tax(first_member), yuan("51.00"));
    let second = f.period("2027-05", "2027-05");
    f.member(second.id, jia, PayMethod::Annual, true);
    let on_second = f.tax_difference(second.id, jia, first.id, "2.00");
    let assembled = f.assemble("2027-05");
    assert_eq!(
        person(&assembled, "T0001").tax.already_withheld_cents,
        yuan("49.00")
    );
    assert!(!person(&assembled, "T0001").tax.claims_month);
    f.void_adjustment(on_second);
    assert_eq!(
        person(&f.assemble("2027-05"), "T0001")
            .tax
            .already_withheld_cents,
        yuan("51.00")
    );
}

/// 不计发的人装配出的 `tax` 全是零，只有 `agent_tax_cents` 照名单行。
#[test]
fn a_person_who_is_not_paid_gets_a_zero_tax_context() {
    let mut f = Fixture::new("pay_input_not_paid");
    let (jia, _jan, _jan_member) = one_person(&f, "2027-01", "2027-01");
    f.close("2027-01", "2027-02-05 09:00:00");
    f.deduction(jia, "child_education", "1,000.00", "2027-01");
    let feb = f.period("2027-02", "2027-02");
    let feb_member = f.member(feb.id, jia, PayMethod::Annual, false);
    f.agent_tax(feb_member, "123.00");

    let assembled = f.assemble("2027-02");
    let jia_input = person(&assembled, "T0001");
    assert!(!jia_input.included);
    assert_eq!(jia_input.tax.history, TaxHistory::default());
    assert_eq!(jia_input.tax.sibling, None);
    assert_eq!(jia_input.tax.already_withheld_cents, 0);
    assert!(jia_input.tax.claims_month);
    assert_eq!(jia_input.tax.extra_deduction_cents, 0);
    assert_eq!(jia_input.tax.agent_tax_cents, Some(yuan("123.00")));
}

/// 更正发放日期把一个已封账月份挪到另一个已封账月份的税款所属期：之后那一期装配出的 `history.months_employed`
/// 仍只按税款所属期数，两笔的钱都进累计。
#[test]
fn moving_a_closed_month_into_another_tax_period_does_not_double_the_months() {
    let mut f = Fixture::new("pay_input_moved");
    let (jia, _jan, jan_member) = one_person(&f, "2027-01", "2027-01");
    f.close("2027-01", "2027-02-05 09:00:00");
    let feb = f.period("2027-02", "2027-02");
    let feb_member = f.member(feb.id, jia, PayMethod::Annual, true);
    f.manual(feb_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-02", "2027-03-05 09:00:00");
    let jan_tax = f.stored_tax(jan_member);
    let feb_tax = f.stored_tax(feb_member);
    // 更正发放日期：2 月的工资其实 1 月就发了，税款所属期改成 2027-01
    let mut moved = period_by_month(f.conn(), pay("2027-02")).expect("取月份");
    moved.tax_period = tax("2027-01");
    moved.actual_pay_date = Some(day("2027-01-28"));
    repo::pay::update_pay_period(f.conn(), &moved, AT, BY).expect("更正税款所属期");
    f.period("2027-03", "2027-03");
    f.member(f.period_id("2027-03"), jia, PayMethod::Annual, true);

    let assembled = f.assemble("2027-03");
    let jia_input = person(&assembled, "T0001");
    assert_eq!(
        jia_input.tax.history.months_employed, 1,
        "两个月份同一个税款所属期只算一个月"
    );
    assert_eq!(jia_input.tax.history.income_cents, 2 * JIA_GROSS);
    assert_eq!(jia_input.tax.history.special_deduction_cents, 2 * PENSION);
    assert_eq!(jia_input.tax.history.tax_paid_cents, jan_tax + feb_tax);
}

/// 年中入职的人 `employed` 是入职日到月末；月中离职的是月初到离开的前一天；整月的人是 `None`；
/// 一天都不在职的人不进输入，提示去检查档案或重新取名单。
#[test]
fn employed_dates_cover_a_partial_month_and_are_none_for_a_full_month() {
    let f = Fixture::new("pay_input_employed");
    f.seed_rules("2026-01");
    let people = [
        ("T0001", "测试甲", "2015-07-01", PayMethod::Annual),
        ("T0004", "测试丁", "2027-03-15", PayMethod::Annual),
        ("T0005", "测试戊", "2019-01-10", PayMethod::Monthly),
        ("T0006", "测试己", "2019-02-10", PayMethod::Monthly),
        ("T0007", "测试庚", "2027-04-01", PayMethod::Annual),
    ];
    let mut ids = Vec::new();
    for (employee_no, name, entry, method) in people {
        let employee = f.employee(employee_no, name, entry);
        f.standard(employee, method, "2026-01", "180,000.00");
        ids.push((employee, method));
    }
    // 戊 3 月 20 日离职（离开当天不算在职），己 3 月 1 日离职
    f.departure(ids[2].0, "2027-03-20");
    f.departure(ids[3].0, "2027-03-01");
    let mar = f.period("2027-03", "2027-03");
    for (employee, method) in &ids {
        f.member(mar.id, *employee, *method, true);
    }

    let assembled = f.assemble("2027-03");
    assert_eq!(person(&assembled, "T0001").employed, None, "整月在职");
    assert_eq!(
        person(&assembled, "T0004").employed,
        Some((day("2027-03-15"), day("2027-03-31"))),
        "月中入职：入职日到月末"
    );
    assert_eq!(
        person(&assembled, "T0005").employed,
        Some((day("2027-03-01"), day("2027-03-19"))),
        "月中离职：月初到离开的前一天"
    );
    let skipped: Vec<String> = assembled
        .skipped
        .iter()
        .map(|problem| problem.message.clone())
        .collect();
    let hint = "在 2027-03 没有一天处于在职状态（入职之前或已经离职），不计算；确实要发请检查档案里的日期或重新取名单";
    assert_eq!(
        skipped,
        vec![
            format!("测试己（T0006）：{hint}"),
            format!("测试庚（T0007）：{hint}"),
        ]
    );
    assert_eq!(assembled.input.employees.len(), 3);
    // 月中入职的人按不足整月折算
    let output = calculate_of(&assembled);
    let full = output.lines[0].amounts[pay_item::FIXED_WAGE];
    let partial = output.lines[1].amounts[pay_item::FIXED_WAGE];
    assert!(
        partial > 0 && partial < full,
        "{partial} 应当在 0 和 {full} 之间"
    );
}

/// 同一个月里离开又复职（两段在职）：`employed` 取第一段，进 `split_employment`，页面据此提醒。
#[test]
fn someone_who_left_and_came_back_within_the_month_is_paid_for_the_first_stretch() {
    let f = Fixture::new("pay_input_split");
    f.seed_rules("2026-01");
    let xin = f.employee("T0008", "测试辛", "2015-07-01");
    f.standard(xin, PayMethod::Annual, "2026-01", "180,000.00");
    f.departure(xin, "2027-03-10");
    f.rehire(xin, "2027-03-20");
    let mar = f.period("2027-03", "2027-03");
    f.member(mar.id, xin, PayMethod::Annual, true);

    let assembled = f.assemble("2027-03");
    assert_eq!(
        person(&assembled, "T0008").employed,
        Some((day("2027-03-01"), day("2027-03-09"))),
        "按第一段在职的日子算"
    );
    assert_eq!(assembled.split_employment, vec![xin]);
}

// ---------- 封账的拦截 ----------

/// `ensure_editable` 对已封账月份的提示和二期开发方案 2.3 一字不差；作废的月份另一种提示；触发器拦下的写入换成同一句。
#[test]
fn ensure_editable_gives_the_fixed_message_for_a_closed_period() {
    let mut f = Fixture::new("pay_input_locked");
    let (_, jan, _) = one_person(&f, "2027-01", "2027-01");
    let feb = f.period("2027-02", "2027-02");
    f.close("2027-01", "2027-02-10 15:30:00");
    let fixed = "2027-01 已于2027-02-10封账，更正请在之后的月份做补发或补扣";

    // 编辑中的月份放行，并把月份记录交给调用方
    let editable = ensure_editable(f.conn(), feb.id).expect("编辑中的月份放行");
    assert_eq!(editable.id, feb.id);
    assert_eq!(editable.status, PeriodStatus::Open);
    // 已封账：文字固定
    assert_eq!(
        message_of(ensure_editable(f.conn(), jan.id).expect_err("已封账的月份被拦住")),
        fixed
    );
    // 已作废：另一种提示
    let scrap = f.period("2027-03", "2027-03");
    f.void_period("2027-03");
    assert_eq!(
        message_of(ensure_editable(f.conn(), scrap.id).expect_err("已作废的月份被拦住")),
        "2027-03 的工资表已作废，不能再修改"
    );
    // 不存在的月份
    assert!(ensure_editable(f.conn(), PayPeriodId(9_999)).is_err());

    // 绕过服务层直接往已封账月份写名单，被触发器拒绝；经 explain_write_error 换成同一句
    let error = repo::pay::insert_pay_member(
        f.conn(),
        &mut PayMember {
            id: PayMemberId(0),
            period_id: jan.id,
            employee_id: EmployeeId(1),
            pay_method: PayMethod::Annual,
            included: true,
            off_reason: String::new(),
            off_note: String::new(),
            joined_by: JoinSource::Rule,
            active: true,
            department_id: None,
            agent_tax_cents: None,
            agent_tax_at: String::new(),
            agent_tax_by: String::new(),
            agent_tax_source: String::new(),
            negative_note: String::new(),
        },
        AT,
        BY,
    )
    .expect_err("触发器拒绝往已封账月份写名单");
    assert!(repo::pay::is_locked_period(&error));
    assert_eq!(
        message_of(explain_write_error(f.conn(), error, jan.id)),
        fixed
    );
    // 别的存储错误原样包起来
    assert!(matches!(
        explain_write_error(f.conn(), StorageError::NotFound("测试"), jan.id),
        AppError::Storage(StorageError::NotFound("测试"))
    ));
    // 按月份取不到时报"还没有建立"
    assert_eq!(
        period_by_month(f.conn(), pay("2027-12"))
            .err()
            .map(message_of)
            .expect("没有这个月份"),
        "还没有建立 2027-12 的工资表"
    );
}

// ---------- 从快照取回一笔的数 ----------

/// 从已封账月份的快照取回的收入、专项扣除、手工的其他扣除（调 `payroll_run::tax_amounts`），就是当时第 7 步传给
/// `tax_for_period` 的本笔三项：拿取回的三项拼成 `current` 再算一遍，`this_tax_cents` 等于存下的 R（没被改成扣缴端的数的人）。
#[test]
fn tax_amounts_from_a_snapshot_match_what_calculate_computes() {
    let mut f = Fixture::new("pay_input_snapshot_amounts");
    f.seed_rules("2026-01");
    f.add_annuity_item();
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    let yi = f.employee("T0002", "测试乙", "2020-03-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.standard(yi, PayMethod::Monthly, "2026-01", "20,000.00");
    f.deduction(jia, "child_education", "2,000.00", "2027-01");
    // 第一笔：工资月份 2027-01，税款所属期 2027-02
    let first = f.period("2027-01", "2027-02");
    let first_jia = f.member(first.id, jia, PayMethod::Annual, true);
    let first_yi = f.member(first.id, yi, PayMethod::Monthly, true);
    for member in [first_jia, first_yi] {
        f.manual(member, pay_item::SOCIAL_PENSION, "2,000");
        f.manual(member, pay_item::VILLAGE_ALLOWANCE, "1,000");
        f.manual(member, pay_item::ATTENDANCE_DEDUCTION, "200");
        f.manual(member, ANNUITY, "300");
    }
    f.close("2027-01", "2027-02-10 09:00:00");
    // 第二笔：同一税款所属期的另一份工资表；乙的 R 被改成扣缴端的数（系统数 + 1.00）
    let second = f.period("2027-02", "2027-02");
    let second_jia = f.member(second.id, jia, PayMethod::Annual, true);
    let second_yi = f.member(second.id, yi, PayMethod::Monthly, true);
    for member in [second_jia, second_yi] {
        f.manual(member, pay_item::SOCIAL_PENSION, "2,000");
        f.manual(member, pay_item::VILLAGE_ALLOWANCE, "1,000");
        f.manual(member, pay_item::ATTENDANCE_DEDUCTION, "200");
        f.manual(member, ANNUITY, "300");
    }
    let system_yi = tax_of(&f.assemble("2027-02"), "T0002");
    let overridden_yi = system_yi + yuan("1.00");
    f.entry(
        second_yi,
        pay_item::INCOME_TAX,
        Some(&format!(
            "{}.{:02}",
            overridden_yi / 100,
            overridden_yi % 100
        )),
        EntryOrigin::Override,
        "",
    );
    f.close("2027-02", "2027-02-25 09:00:00");

    let mut checked = 0;
    for period in [first.id, second.id] {
        for stored in repo::pay::pay_snapshots(f.conn(), period).expect("读快照") {
            let doc = snapshot::decode(&stored.document_json).expect("解码快照");
            let line = snapshot::decode_result(&stored.result_json).expect("解码结果");
            let that = &doc.input.employees[0];
            let taken =
                payroll_run::tax_amounts(&doc.input.items, &that.adjustments, &line.amounts)
                    .expect("从快照取回三项");
            // 和 calculate 第 7 步一样：三项加上同期前几笔的、再加上本笔认领的扣除额
            let mut current = TaxPeriodAmounts {
                income_cents: taken.income_cents,
                special_deduction_cents: taken.special_deduction_cents,
                extra_deduction_cents: taken.extra_deduction_cents,
            };
            if let Some(sibling) = &that.tax.sibling {
                current.income_cents += sibling.income_cents;
                current.special_deduction_cents += sibling.special_deduction_cents;
                current.extra_deduction_cents += sibling.extra_deduction_cents;
            }
            current.extra_deduction_cents += that.tax.extra_deduction_cents;
            let params = pay_rule::resolve(&doc.input.rules, doc.input.month, doc.input.tax_period)
                .expect("快照里的参数取得齐")
                .tax;
            let result = tax::tax_for_period(
                &that.tax.history,
                &current,
                that.tax.already_withheld_cents,
                that.tax.claims_month,
                &params,
            )
            .expect("算得出来");
            let stored_r = line.amounts[pay_item::INCOME_TAX];
            if line.overrides.is_empty() {
                assert_eq!(
                    result.this_tax_cents,
                    stored_r,
                    "{} 在 {} 的三项取回来再算，R 应当一样",
                    that.employee_no,
                    doc.input.month.display()
                );
            } else {
                // 被改成扣缴端的数的人：系统数照算、不采用
                assert_eq!(line.overrides, vec![pay_item::INCOME_TAX.to_string()]);
                assert_eq!(result.this_tax_cents + yuan("1.00"), stored_r);
            }
            // 取回的三项本身：收入 = J（驻村补贴计入应发，没有不计入应发而计税的项）、专项扣除 = 养老、
            // 其他扣除只有手工的企业年金（不含认领的扣除额）
            assert_eq!(taken.income_cents, line.amounts[pay_item::GROSS_PAY]);
            assert_eq!(taken.special_deduction_cents, PENSION);
            assert_eq!(taken.extra_deduction_cents, yuan("300.00"));
            checked += 1;
        }
    }
    assert_eq!(checked, 4, "两个月份各两人，一人一行快照");
}

// ---------- 别的装配规则 ----------

/// 复职的人沿用累计：以前的月份接着算，离开的月份（没有他的工资月份）不计入任职受雇月份数。
#[test]
fn a_rehired_person_keeps_their_cumulative_numbers() {
    let mut f = Fixture::new("pay_input_rehired");
    let (jia, _jan, _jan_member) = one_person(&f, "2027-01", "2027-01");
    f.close("2027-01", "2027-02-05 09:00:00");
    let feb = f.period("2027-02", "2027-02");
    let feb_member = f.member(feb.id, jia, PayMethod::Annual, true);
    f.manual(feb_member, pay_item::SOCIAL_PENSION, "2,000");
    f.close("2027-02", "2027-03-05 09:00:00");
    // 3 月 1 日离职、5 月 1 日复职；3、4 月没有他的工资月份
    f.departure(jia, "2027-03-01");
    f.rehire(jia, "2027-05-01");
    let may = f.period("2027-05", "2027-05");
    let may_member = f.member(may.id, jia, PayMethod::Annual, true);
    f.manual(may_member, pay_item::SOCIAL_PENSION, "2,000");

    let assembled = f.assemble("2027-05");
    let jia_input = person(&assembled, "T0001");
    assert_eq!(jia_input.employed, None, "复职当月从 1 日起整月在职");
    assert_eq!(
        jia_input.tax.history.income_cents,
        2 * JIA_GROSS,
        "以前的月份接着算"
    );
    assert_eq!(
        jia_input.tax.history.months_employed, 2,
        "离开的 3、4 月不算"
    );
}

/// 名单口径和现行薪酬标准的发法不一致：不进输入，提示"重新取名单"。
#[test]
fn a_member_whose_standard_and_roster_method_disagree_is_skipped_with_a_hint() {
    let f = Fixture::new("pay_input_method_mismatch");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    let yi = f.employee("T0002", "测试乙", "2020-03-01");
    // 甲的薪酬标准是固定月金额，名单行上却是年薪制
    f.standard(jia, PayMethod::Monthly, "2026-01", "5,000.00");
    f.standard(yi, PayMethod::Annual, "2026-01", "180,000.00");
    let jan = f.period("2027-01", "2027-01");
    f.member(jan.id, jia, PayMethod::Annual, true);
    f.member(jan.id, yi, PayMethod::Annual, true);

    let assembled = f.assemble("2027-01");
    assert_eq!(assembled.input.employees.len(), 1);
    assert_eq!(person(&assembled, "T0002").employee_id, yi);
    assert_eq!(assembled.member_ids.len(), 1);
    assert_eq!(assembled.skipped.len(), 1);
    let skipped = &assembled.skipped[0];
    assert_eq!(skipped.employee, jia);
    assert_eq!(skipped.employee_no, "T0001");
    assert_eq!(skipped.name, "测试甲");
    assert_eq!(
        skipped.message,
        "测试甲（T0001）：名单口径（年薪制）和现行薪酬标准的发法（固定月金额）不一致，请点「重新取名单」"
    );
}

/// 没有薪酬标准的人照样进输入（`standard` 是 `None`），由整月计算报"没有现行有效的薪酬标准"。
#[test]
fn a_member_without_a_standard_stays_in_the_input_for_the_calculation_to_report() {
    let f = Fixture::new("pay_input_no_standard");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    let yi = f.employee("T0002", "测试乙", "2020-03-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    let jan = f.period("2027-01", "2027-01");
    let jia_member = f.member(jan.id, jia, PayMethod::Annual, true);
    let yi_member = f.member(jan.id, yi, PayMethod::Annual, true);
    f.manual(jia_member, pay_item::SOCIAL_PENSION, "2,000");
    f.manual(yi_member, pay_item::SOCIAL_PENSION, "2,000");

    let assembled = f.assemble("2027-01");
    assert!(assembled.skipped.is_empty());
    assert_eq!(
        person(&assembled, "T0001")
            .standard
            .as_ref()
            .map(|s| s.amount_cents),
        Some(JIA_ANNUAL)
    );
    assert_eq!(person(&assembled, "T0002").standard, None);
    let output = payroll_run::calculate(&assembled.input).expect("整月算得出来");
    assert_eq!(output.problems.len(), 1);
    assert_eq!(output.problems[0].employee_id, yi);
    assert!(
        output.problems[0]
            .error
            .message
            .contains("没有现行有效的薪酬标准"),
        "{}",
        output.problems[0].error.message
    );
}

/// 期初累计数的截至月份不早于本期、档案已作废的人不进输入，各带一条说明。
#[test]
fn a_wrong_opening_and_a_voided_employee_are_skipped_with_hints() {
    let f = Fixture::new("pay_input_skipped");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    let yi = f.employee("T0002", "测试乙", "2020-03-01");
    let bing = f.employee("T0003", "测试丙", "2019-06-01");
    for employee in [jia, yi, bing] {
        f.standard(employee, PayMethod::Annual, "2026-01", "180,000.00");
    }
    // 乙的期初累计数截至 2027-03，却要算 2027-02：填错了
    f.opening(yi, ("10.00", "0.00", "0.00", "0.00"), 2, "2027-03");
    let jan = f.period("2027-02", "2027-02");
    f.member(jan.id, jia, PayMethod::Annual, true);
    f.member(jan.id, yi, PayMethod::Annual, true);
    f.member(jan.id, bing, PayMethod::Annual, true);
    // 丙的档案作废
    repo::employee::void_employee(f.conn(), bing, AT, BY).expect("作废档案");

    let assembled = f.assemble("2027-02");
    assert_eq!(assembled.input.employees.len(), 1);
    assert_eq!(assembled.member_ids.len(), 1);
    let messages: Vec<&str> = assembled
        .skipped
        .iter()
        .map(|problem| problem.message.as_str())
        .collect();
    assert_eq!(
        messages,
        vec![
            "测试乙（T0002）：期初累计数的截至月份（2027-03）不早于本期（2027-02），请到个税资料里检查",
            "测试丙（T0003）：档案已作废，请重新取名单",
        ]
    );
}

/// `overrides` 取 `origin = override` 的格（被改成扣缴端数的 R）；系统写入的格不进 `overrides`、也不进 `manual`。
#[test]
fn overrides_come_from_the_cells_whose_origin_is_override() {
    let f = Fixture::new("pay_input_overrides");
    f.seed_rules("2026-01");
    let jia = f.employee("T0001", "测试甲", "2015-07-01");
    let yi = f.employee("T0002", "测试乙", "2020-03-01");
    f.standard(jia, PayMethod::Annual, "2026-01", "180,000.00");
    f.standard(yi, PayMethod::Annual, "2026-01", "180,000.00");
    let jan = f.period("2027-01", "2027-01");
    let jia_member = f.member(jan.id, jia, PayMethod::Annual, true);
    let yi_member = f.member(jan.id, yi, PayMethod::Annual, true);
    f.manual(jia_member, pay_item::SOCIAL_PENSION, "2,000");
    f.manual(yi_member, pay_item::SOCIAL_PENSION, "2,000");
    // 甲：R 被改成扣缴端的数 45.00；乙：系统写入的 R 51.00
    f.entry(
        jia_member,
        pay_item::INCOME_TAX,
        Some("45.00"),
        EntryOrigin::Override,
        "",
    );
    f.entry(
        yi_member,
        pay_item::INCOME_TAX,
        Some("51.00"),
        EntryOrigin::Calculated,
        "",
    );

    let assembled = f.assemble("2027-01");
    assert_eq!(
        person(&assembled, "T0001").overrides,
        vec![(pay_item::INCOME_TAX.to_string(), yuan("45.00"))]
    );
    assert!(person(&assembled, "T0002").overrides.is_empty());
    assert!(
        assembled.input.employees.iter().all(|employee| employee
            .manual
            .iter()
            .all(|(code, _)| *code != pay_item::INCOME_TAX)),
        "被改过的 R、系统写入的 R 都不进 manual"
    );
    assert_eq!(tax_of(&assembled, "T0001"), yuan("45.00"), "采用改过的数");
    assert_eq!(tax_of(&assembled, "T0002"), yuan("51.00"), "系统数照算");
}

/// 名单里已经移出（`active = 0`）的人不进输入，也不算"算不出来"。
#[test]
fn members_who_left_the_roster_are_not_assembled() {
    let f = Fixture::new("pay_input_inactive");
    let (_, _jan, jia_member) = one_person(&f, "2027-01", "2027-01");
    let mut member = repo::pay::pay_member(f.conn(), jia_member)
        .expect("读名单行")
        .expect("名单行在");
    member.active = false;
    repo::pay::update_pay_member(f.conn(), &member, AT, BY).expect("移出名单");

    let assembled = f.assemble("2027-01");
    assert!(assembled.input.employees.is_empty());
    assert!(assembled.member_ids.is_empty());
    assert!(assembled.skipped.is_empty());
}
