//! WP13 的验收：个税资料的用例（`hr_app::pay::tax_data`）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、部门、参数用 `hr-storage` 的仓储函数直接写进同一个数据文件
//! （编造的数据）。已封账的月份在测试里直接把状态改成"已封账"（封账本身是 WP17 的用例，这里只要它的效果）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成 `yuan("…")`
//! 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。每个测试用自己的临时目录
//! （系统临时目录下带进程号的本项目专属目录），测完清理。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::tax_data::{
    FIELD_AMOUNT, FIELD_EMPLOYEE, FIELD_END_MONTH, FIELD_KIND, FIELD_START_MONTH,
    FIELD_TAX_OPENING, REFERENCE_PARAMS_NOTE, TRACEBACK_HINT, inside_opening_hint,
};
use hr_app::pay::view::{TaxDeductionRow, TaxOpeningDraft, TaxOpeningReport, TaxOpeningWarning};
use hr_app::{AppError, HrService};
use hr_domain::DomainError;
use hr_domain::clock;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{
    AuditEntry, Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit,
    UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    EntryOrigin, PayItemId, PayMember, PayMonth, PayPeriod, PayRule, PayRuleId, PeriodStatus,
    SalaryStandard, SalaryStandardId, StandardSource, TaxDeduction, TaxDeductionId, TaxOpening,
    TaxOpeningId, TaxPeriod,
};
use hr_domain::pay_rule;
use hr_domain::pay_rule::keys;
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 「扣除项目」字典里预置的几个取值的编码（预置清单在总纲 3.8；领域层还没有给它们定常量，测试里先写在这里）。
const CHILD_EDUCATION: &str = "child_education";
const CONTINUING_EDUCATION: &str = "continuing_education";
const ELDERLY_SUPPORT: &str = "elderly_support";
const HOUSING_LOAN: &str = "housing_loan";
const HOUSING_RENT: &str = "housing_rent";
const INFANT_CARE: &str = "infant_care";
/// 预置的「扣除项目」里"其他扣除"的编码：参考标准里没有这一种。
const OTHER_KIND: &str = "other";
/// 「不计发原因」字典里"借调"的编码。
const OFF_SECONDMENT: &str = "secondment";
/// 领域层"累计已预扣税额比按累计收入算出来的还多"那条提醒的原句。
const MORE_TAX_WARNING: &str = "期初的累计已预扣税额比按累计收入算出来的还多，请核对";
/// 领域层"任职受雇月份数是 0 而累计收入不为 0"那条提醒的原句。
const ZERO_MONTHS_WARNING: &str = "任职受雇月份数是 0 而累计收入不为 0，请核对";

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// 以元为单位的金额换成整数"分"（`6,000.00` → 600000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

fn ym(text: &str) -> YearMonth {
    YearMonth::parse(text).expect("测试月份有效")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn tp(text: &str) -> TaxPeriod {
    TaxPeriod::parse(text).expect("测试税款所属期有效")
}

/// 用例被拒时给使用者看的那句话：服务层自己给的一句（`Message`），或者领域层那句原样带出来的（`Domain`）。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        AppError::Domain(error) => error.message,
        other => panic!("应当是给使用者看的一句话，实际是 {other:?}"),
    }
}

/// 用例按字段报回的问题（`Issues`）里的全部错误。
fn issues_of(error: AppError) -> Vec<DomainError> {
    match error {
        AppError::Issues(issues) => issues.errors,
        other => panic!("应当是按字段报回的问题，实际是 {other:?}"),
    }
}

/// 用例按字段报回的那**一条**问题（多了少了都不行）。
fn single_issue(error: AppError) -> DomainError {
    let mut issues = issues_of(error);
    assert_eq!(issues.len(), 1, "应当只有一条问题：{issues:?}");
    issues.pop().expect("刚断言过有一条")
}

/// 一条还没保存的期初累计数：各项金额以元为单位给，`months` 是任职受雇月份数；年度、来源、编号由服务层定，
/// 这里故意不填对（看服务层采不采信）。
fn opening_row(
    employee: EmployeeId,
    as_of: &str,
    months: u32,
    income: &str,
    special: &str,
    extra: &str,
    tax: &str,
) -> TaxOpening {
    TaxOpening {
        id: TaxOpeningId(4_242),
        employee_id: employee,
        tax_year: 1999,
        as_of_month: tp(as_of),
        cumulative_income_cents: yuan(income),
        cumulative_special_deduction_cents: yuan(special),
        cumulative_extra_deduction_cents: yuan(extra),
        cumulative_tax_cents: yuan(tax),
        months_employed: months,
        source: "imported".to_string(),
        note: String::new(),
    }
}

/// 一条各项都是 0 的期初累计数。
fn zero_row(employee: EmployeeId, as_of: &str, months: u32) -> TaxOpening {
    opening_row(employee, as_of, months, "0.00", "0.00", "0.00", "0.00")
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_tax_data_{tag}_{}",
            std::process::id()
        ));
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

/// 一个打开着的服务和它的数据目录。测试数据直接写进同一个数据文件，用例走服务层。
// 字段按这个顺序声明：Rust 按声明顺序释放字段，服务（连同它打开的连接）先关掉，临时目录才删得掉（Windows 上文件被占用着删不了）。
struct Fixture {
    service: Arc<HrService>,
    _dir: TempDir,
}

impl Fixture {
    /// 用服务打开（第一次打开会预置字典、工资项目；库里没有任何参数版本），操作人是 [`BY`]。
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self { service, _dir: dir }
    }

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对；用完就关掉，
    /// 不在服务层做事的时候占着它。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 建一个测试单位和它下面的几个部门：`(编码, 名称, 排序值)`，返回各部门的编号。
    fn departments(&self, specs: &[(&str, &str, u32)]) -> Vec<DepartmentId> {
        self.raw(|conn| {
            let mut unit = Unit {
                id: UnitId(0),
                code: "TST".to_string(),
                name: "测试单位（编造）".to_string(),
                short_name: "测试".to_string(),
                sort_order: 1,
                status: ItemStatus::Active,
            };
            repo::org::insert_unit(conn, &mut unit, AT, BY).expect("写单位");
            specs
                .iter()
                .map(|(code, name, sort_order)| {
                    let mut department = Department {
                        id: DepartmentId(0),
                        unit_id: unit.id,
                        parent_id: None,
                        code: code.to_string(),
                        name: name.to_string(),
                        sort_order: *sort_order,
                        status: ItemStatus::Active,
                    };
                    repo::org::insert_department(conn, &mut department, AT, BY).expect("写部门");
                    department.id
                })
                .collect()
        })
    }

    /// 登记一个人：在岗，在 `department`（可以没有部门）。`entry` 是最初入职日期和进入本公司时间（都填它），
    /// `None` 是两样都不填。身份证号用不存在的地址码，全部编造。
    fn employee(
        &self,
        employee_no: &str,
        name: &str,
        department: Option<DepartmentId>,
        entry: Option<&str>,
    ) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: entry.map(day),
                first_entry_date: entry.map(day),
                employment_status: codes::status::ON_DUTY.to_string(),
                department_id: department,
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 登记一个人：最初入职日期和进入本公司时间都是 2015-07-01，在岗，在 `department`（可以没有部门）。
    fn employee_in(
        &self,
        employee_no: &str,
        name: &str,
        department: Option<DepartmentId>,
    ) -> EmployeeId {
        self.employee(employee_no, name, department, Some("2015-07-01"))
    }

    /// 作废一名员工的档案（记录还在库里）。
    fn void_employee(&self, employee: EmployeeId) {
        self.raw(|conn| repo::employee::void_employee(conn, employee, AT, BY).expect("作废员工"));
    }

    /// 直接往库里写一段薪酬标准：年薪制 180,000.00（固定工资 6,000.00 + 预发绩效 2,700.00 = 应发 8,700.00），
    /// 自 2026-01 起一直有效（算工资要有薪酬标准）。
    fn standard_in(&self, employee: EmployeeId) -> SalaryStandardId {
        self.standard_in_with(employee, "180,000.00")
    }

    /// 同上，年度薪酬由调用方给（以元为单位）。
    fn standard_in_with(&self, employee: EmployeeId, annual: &str) -> SalaryStandardId {
        let mut standard = SalaryStandard {
            id: SalaryStandardId(0),
            employee_id: employee,
            method: hr_domain::pay_model::PayMethod::Annual,
            effective_from: ym("2026-01"),
            effective_to: None,
            amount_cents: yuan(annual),
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        };
        self.raw(|conn| {
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
        });
        standard.id
    }

    /// 直接往库里登一版参数。
    fn seed_rule(&self, key: &str, effective: &str, value: &str) {
        self.raw(|conn| {
            let mut rule = PayRule {
                id: PayRuleId(0),
                rule_key: key.to_string(),
                effective_from: ym(effective),
                value_text: value.to_string(),
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_pay_rule(conn, &mut rule, AT, BY)
                .unwrap_or_else(|error| panic!("写参数 {key}：{error}"));
        });
    }

    /// 把参数按参考值各登一版（没有参考值的不登）。
    fn seed_rules(&self, effective: &str) {
        for spec in pay_rule::RULES {
            if let Some(value) = pay_rule::default_value(spec.key)
                && !value.is_empty()
            {
                self.seed_rule(spec.key, effective, value);
            }
        }
    }

    /// 只登核对期初累计数要用的两个个税参数（按参考值），别的工资规则一版都不登。
    fn seed_tax_rules(&self, effective: &str) {
        for key in [keys::BASIC_DEDUCTION, keys::WITHHOLDING_TABLE] {
            self.seed_rule(
                key,
                effective,
                pay_rule::default_value(key).expect("有个税参数的参考值"),
            );
        }
    }

    /// 停用「扣除项目」里的一个取值。
    fn disable_kind(&self, code: &str) {
        self.raw(|conn| {
            let mut item = repo::dict::dict_items(conn, codes::dict::DEDUCTION_KIND)
                .expect("读扣除项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("预置里有 {code}"));
            item.enabled = false;
            repo::dict::update_dict_item(conn, &item, AT, BY).expect("停用取值");
        });
    }

    /// 新建一个月份：计划发放日期是 `pay_date`，税款所属期由服务层按它带出。
    fn create(&self, month: &str, pay_date: &str) -> PayPeriod {
        self.service
            .create_period(pay(month), day(pay_date), None)
            .expect("新建工资月份")
    }

    /// 直接把一个编辑中的月份改成已封账（封账本身的用例在 WP17）。
    fn close(&self, month: &str, closed_at: &str) {
        self.raw(|conn| {
            let mut period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            assert_eq!(period.status, PeriodStatus::Open, "只有编辑中的月份能封账");
            period.status = PeriodStatus::Closed;
            period.closed_at = closed_at.to_string();
            period.closed_by = "测试封账人".to_string();
            repo::pay::update_pay_period(conn, &period, AT, BY).expect("直接改成已封账");
        });
    }

    /// 某个月的月份记录现值。
    fn period_of(&self, month: &str) -> PayPeriod {
        self.raw(|conn| {
            repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了")
        })
    }

    /// 某个月这个人的名单行（含已移出的）；没有返回 `None`。
    fn member_row(&self, month: &str, employee: EmployeeId) -> Option<PayMember> {
        let period_id = self.period_of(month).id;
        self.raw(|conn| repo::pay::pay_member_of(conn, period_id, employee).expect("读名单行"))
    }

    /// 某个月这个人存下的全部格：（项目编码，金额，来源），按项目编码排列。
    fn cells(&self, month: &str, employee: EmployeeId) -> Vec<(String, Option<i64>, EntryOrigin)> {
        let member = self.member_row(month, employee).expect("在名单里").id;
        self.raw(|conn| {
            let items: Vec<(PayItemId, String)> = repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .map(|item| (item.id, item.code))
                .collect();
            let mut cells: Vec<(String, Option<i64>, EntryOrigin)> =
                repo::pay::pay_entries_of(conn, member)
                    .expect("读格子")
                    .into_iter()
                    .map(|entry| {
                        let code = items
                            .iter()
                            .find(|(id, _)| *id == entry.item_id)
                            .map(|(_, code)| code.clone())
                            .unwrap_or_default();
                        (code, entry.amount_cents, entry.origin)
                    })
                    .collect();
            cells.sort_by(|left, right| left.0.cmp(&right.0));
            cells
        })
    }

    /// 某人格子里某一项目的金额；没有这一格返回 `None`。
    fn amount_of(&self, month: &str, employee: EmployeeId, code: &str) -> Option<i64> {
        self.cells(month, employee)
            .into_iter()
            .find(|(item, _, _)| item == code)
            .and_then(|(_, cents, _)| cents)
    }

    /// 操作日志里某种操作、某类对象的记录，新的在前。
    fn audit(&self, action: &str, entity_type: &str) -> Vec<AuditEntry> {
        self.raw(|conn| {
            repo::system::audit_log(conn, None, 1000)
                .expect("读操作日志")
                .into_iter()
                .filter(|entry| entry.action == action && entry.entity_type == entity_type)
                .collect()
        })
    }

    /// 一条还没保存的扣除记录（编号是 0）：`to` 是截止的税款所属期，`None` 是一直有效；金额以元为单位给。
    fn draft(
        &self,
        employee: EmployeeId,
        kind: &str,
        amount: &str,
        start: &str,
        end: Option<&str>,
    ) -> TaxDeduction {
        TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: employee,
            kind: kind.to_string(),
            amount_cents: yuan(amount),
            start_month: tp(start),
            end_month: end.map(tp),
            note: String::new(),
            voided: false,
        }
    }

    /// 库里的某一条扣除记录（作废的也取得到）。
    fn stored(&self, id: TaxDeductionId) -> Option<TaxDeduction> {
        self.raw(|conn| repo::pay::tax_deduction(conn, id).expect("取扣除记录"))
    }

    /// 某人库里的全部扣除记录（含作废的），按起始月份、编号排列。
    fn records(&self, employee: EmployeeId) -> Vec<TaxDeduction> {
        self.raw(|conn| {
            let mut records =
                repo::pay::tax_deductions(conn, Some(employee), true).expect("读扣除记录");
            records.sort_by(|left, right| {
                (left.start_month, left.id).cmp(&(right.start_month, right.id))
            });
            records
        })
    }

    /// 某人各条记录的"种类、起、止、金额、是否作废"，用来比较"库里的记录有没有被动过"。
    fn shape_of(
        &self,
        employee: EmployeeId,
    ) -> Vec<(String, TaxPeriod, Option<TaxPeriod>, i64, bool)> {
        self.records(employee)
            .into_iter()
            .map(|record| {
                (
                    record.kind,
                    record.start_month,
                    record.end_month,
                    record.amount_cents,
                    record.voided,
                )
            })
            .collect()
    }

    /// 走服务层保存一条扣除记录，返回保存后的提示。
    fn save(&self, record: &mut TaxDeduction) -> Vec<String> {
        self.service
            .save_tax_deduction(record)
            .expect("保存扣除记录")
    }

    /// 走服务层保存一条扣除记录，应当被拒；返回被拒的原因。
    fn save_err(&self, record: &mut TaxDeduction) -> AppError {
        self.service
            .save_tax_deduction(record)
            .expect_err("应当被拒")
    }

    /// 某人某一年度的期初累计数；没有返回 `None`。
    fn opening(&self, employee: EmployeeId, tax_year: i16) -> Option<TaxOpening> {
        self.raw(|conn| repo::pay::tax_opening(conn, employee, tax_year).expect("取期初累计数"))
    }

    /// 走服务层取小向导的默认值。
    fn drafts(&self, tax_year: i16, as_of: &str) -> Vec<TaxOpeningDraft> {
        self.service
            .tax_opening_drafts(tax_year, tp(as_of))
            .expect("取期初累计数的默认值")
    }

    /// 走服务层保存一年的期初累计数。
    fn save_openings(&self, tax_year: i16, rows: Vec<TaxOpening>) -> TaxOpeningReport {
        self.service
            .save_tax_openings(tax_year, rows)
            .expect("保存期初累计数")
    }

    /// 走服务层保存一年的期初累计数，应当被拒；返回被拒的原因。
    fn save_openings_err(&self, tax_year: i16, rows: Vec<TaxOpening>) -> AppError {
        self.service
            .save_tax_openings(tax_year, rows)
            .expect_err("应当被拒")
    }

    /// 保存后应当带回来的一条提醒（文字前面带"某（工号）："）。
    fn warning(
        &self,
        employee: EmployeeId,
        employee_no: &str,
        name: &str,
        text: &str,
    ) -> TaxOpeningWarning {
        TaxOpeningWarning {
            employee,
            employee_no: employee_no.to_string(),
            name: name.to_string(),
            message: format!("{name}（{employee_no}）：{text}"),
        }
    }
}

// ---------- 扣除记录：重叠、金额、月份、字典 ----------

/// 同一个人同一种扣除的各段不能重叠：从中间伸进去、从前面伸进去、同一个月起都报一句带姓名、种类、两段日期段的话，
/// 什么都不写；首尾相接、别的种类、别的人不算重叠；作废原来那一条之后可以再登记。
#[test]
fn overlapping_deductions_of_the_same_kind_are_refused() {
    let f = Fixture::new("overlap");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);

    let mut first = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-03", Some("2026-12"));
    assert_eq!(
        f.save(&mut first),
        Vec::<String>::new(),
        "库里没有已封账的月份，没有提示"
    );
    let first_id = first.id;
    assert_ne!(first_id.0, 0, "保存后编号回填");
    assert_eq!(
        f.stored(first_id).expect("在库里"),
        first,
        "库里的就是保存后的那一条"
    );
    let untouched = f.shape_of(jia);

    // 新的一段从中间伸进已有的一段：问题记在起始月份上
    let mut inside = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-06", Some("2027-05"));
    let problem = single_issue(f.save_err(&mut inside));
    assert_eq!(problem.field, Some(FIELD_START_MONTH));
    assert_eq!(
        problem.message,
        "测试甲（T0001）的「住房贷款利息」在 2026-03 到 2026-12 已经有一条，和这次的 2026-06 到 2027-05 重叠；\
         请把这次的起止月份改到空着的月份，或者先作废原来那一条"
    );
    assert_eq!(inside.id.0, 0, "被拒时传进来的那一条不变");

    // 从前面伸进去：问题记在结束月份上
    let mut before = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-01", Some("2026-03"));
    let problem = single_issue(f.save_err(&mut before));
    assert_eq!(problem.field, Some(FIELD_END_MONTH));
    assert!(
        problem.message.contains("和这次的 2026-01 到 2026-03 重叠"),
        "{}",
        problem.message
    );

    // 同一个月起（已有的是一段范围）
    let mut same_start = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-03", Some("2026-03"));
    let problem = single_issue(f.save_err(&mut same_start));
    assert_eq!(problem.field, Some(FIELD_START_MONTH));
    assert!(
        problem
            .message
            .contains("在 2026-03 到 2026-12 已经有一条，和这次的 2026-03 重叠"),
        "{}",
        problem.message
    );

    // 已有的那一条一直有效：之后起的都重叠，说法跟着变
    let mut open_ended = f.draft(yi, HOUSING_LOAN, "1,000.00", "2026-03", None);
    f.save(&mut open_ended);
    let mut later = f.draft(yi, HOUSING_LOAN, "1,000.00", "2030-01", None);
    let problem = single_issue(f.save_err(&mut later));
    assert_eq!(problem.field, Some(FIELD_START_MONTH));
    assert!(
        problem
            .message
            .contains("自 2026-03 起一直有效，已经有一条，和这次的自 2030-01 起一直有效的重叠"),
        "{}",
        problem.message
    );

    assert_eq!(f.shape_of(jia), untouched, "被拒时甲的记录一个都不动");
    assert_eq!(
        f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION)
            .len(),
        2,
        "被拒的尝试不记日志，只记了保存成功的那两条"
    );

    // 首尾相接不算重叠
    let mut after = f.draft(jia, HOUSING_LOAN, "1,000.00", "2027-01", None);
    assert_eq!(f.save(&mut after), Vec::<String>::new());
    let mut before_first = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-01", Some("2026-02"));
    assert_eq!(f.save(&mut before_first), Vec::<String>::new());

    // 别的种类重叠不算；别的人同一种也不算
    let mut other_kind = f.draft(jia, HOUSING_RENT, "1,500.00", "2026-05", None);
    assert_eq!(f.save(&mut other_kind), Vec::<String>::new());
    let mut other_person = f.draft(yi, HOUSING_RENT, "1,500.00", "2026-05", None);
    assert_eq!(f.save(&mut other_person), Vec::<String>::new());

    // 已有的那一条只有一期：说法是"在 2026-05 已经有一条，和这次的 2026-05 重叠"
    let bing = f.employee_in("T0003", "测试丙", None);
    let mut single = f.draft(bing, HOUSING_RENT, "1,500.00", "2026-05", Some("2026-05"));
    f.save(&mut single);
    let mut same_again = f.draft(bing, HOUSING_RENT, "1,500.00", "2026-05", Some("2026-05"));
    let problem = single_issue(f.save_err(&mut same_again));
    assert!(
        problem
            .message
            .contains("在 2026-05 已经有一条，和这次的 2026-05 重叠"),
        "{}",
        problem.message
    );

    // 作废原来那一条之后，原来重叠的那一段可以登记
    f.service
        .void_tax_deduction(first_id, "测试：登记重复了（编造）")
        .expect("作废");
    let mut freed = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-06", Some("2026-12"));
    assert_eq!(
        f.save(&mut freed),
        Vec::<String>::new(),
        "作废的那一条不再参与比重叠"
    );
    assert!(f.stored(first_id).expect("还在，只是作废了").voided);

    // 日志：对象编号是记录编号，写明谁、哪一种、自几月至几月，不写金额
    let log = f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION);
    assert_eq!(log.len(), 8, "八条登记成功的日志，新的在前");
    let first_log = log.last().expect("最早的一条");
    assert_eq!(
        first_log.entity_id,
        first_id.0.to_string(),
        "对象编号是记录编号"
    );
    assert_eq!(first_log.actor, BY);
    assert!(first_log.changed_fields.is_empty());
    assert_eq!(
        first_log.summary,
        "登记 测试甲（T0001）的扣除：住房贷款利息，税款所属期 2026-03 至 2026-12"
    );
    // "自 2027-01 起一直有效"的那一条（首尾相接的那条）也在
    assert!(
        log.iter().any(|entry| entry.summary
            == "登记 测试甲（T0001）的扣除：住房贷款利息，税款所属期 2027-01 起一直有效"),
        "{:?}",
        log.iter()
            .map(|entry| entry.summary.as_str())
            .collect::<Vec<_>>()
    );
    let before = clock::now_text();
    let mut timed = f.draft(yi, CHILD_EDUCATION, "2,000.00", "2027-01", None);
    f.save(&mut timed);
    let after = clock::now_text();
    let log = f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION);
    assert!(
        before <= log[0].acted_at && log[0].acted_at <= after,
        "日志时间是保存那一刻：{before} / {} / {after}",
        log[0].acted_at
    );
    for entry in &log {
        assert!(
            !entry.summary.contains("1,000.00") && !entry.summary.contains("1,500.00"),
            "日志里不写金额：{}",
            entry.summary
        );
    }
}

/// 金额为负、截止早于起始、扣除项目不在字典里 / 空着 / 停用、员工作废，各报一条按字段的问题，什么都不写；金额为 0 可以。
#[test]
fn negative_amounts_and_reversed_months_are_refused() {
    let f = Fixture::new("negative");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);
    f.void_employee(yi);

    let mut negative = f.draft(jia, HOUSING_RENT, "-0.01", "2026-03", None);
    let problem = single_issue(f.save_err(&mut negative));
    assert_eq!(problem.field, Some(FIELD_AMOUNT));
    assert_eq!(problem.message, "每月金额不能是负数");

    let mut reversed = f.draft(jia, HOUSING_RENT, "1,500.00", "2026-12", Some("2026-03"));
    let problem = single_issue(f.save_err(&mut reversed));
    assert_eq!(problem.field, Some(FIELD_END_MONTH));
    assert_eq!(problem.message, "结束月份不能早于起始月份");

    let mut unknown_kind = f.draft(jia, "school_fee", "1,500.00", "2026-03", None);
    let problem = single_issue(f.save_err(&mut unknown_kind));
    assert_eq!(problem.field, Some(FIELD_KIND));
    assert_eq!(problem.message, "「school_fee」不在扣除项目里，请重新选择");

    let mut no_kind = f.draft(jia, "", "1,500.00", "2026-03", None);
    let problem = single_issue(f.save_err(&mut no_kind));
    assert_eq!(problem.field, Some(FIELD_KIND));
    assert_eq!(problem.message, "请选择扣除项目");

    f.disable_kind(HOUSING_RENT);
    let mut disabled = f.draft(jia, HOUSING_RENT, "1,500.00", "2026-03", None);
    let problem = single_issue(f.save_err(&mut disabled));
    assert_eq!(problem.field, Some(FIELD_KIND));
    assert_eq!(problem.message, "「住房租金」已经停用，请重新选择");

    let mut voided_person = f.draft(yi, HOUSING_LOAN, "1,000.00", "2026-03", None);
    let problem = single_issue(f.save_err(&mut voided_person));
    assert_eq!(problem.field, Some(FIELD_EMPLOYEE));
    assert_eq!(problem.message, "请选择一名没有作废的员工");

    assert!(f.records(jia).is_empty(), "被拒时什么都不写");
    assert!(f.records(yi).is_empty());
    assert_eq!(
        f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION)
            .len(),
        0
    );

    // 金额为 0 可以；首尾是同一期也可以
    let mut zero = f.draft(jia, HOUSING_LOAN, "0.00", "2026-03", Some("2026-03"));
    assert_eq!(f.save(&mut zero), Vec::<String>::new());
    assert_eq!(zero.amount_cents, 0);
}

// ---------- 扣除记录：登记、修改、作废 ----------

/// 登记之后可以修改（金额、起止、种类），作废要原因、只标作废不删除、记一条日志；作废之后不能再改、不能再作废。
#[test]
fn a_deduction_is_edited_in_place_and_voided_only_with_a_reason() {
    let f = Fixture::new("void");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);

    let mut record = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-03", Some("2026-12"));
    f.save(&mut record);
    let id = record.id;

    // 修改：金额、截止月份
    record.amount_cents = yuan("900.00");
    record.end_month = Some(tp("2027-03"));
    assert_eq!(f.save(&mut record), Vec::<String>::new());
    assert_eq!(record.id, id, "修改不改编号");
    let stored = f.stored(id).expect("在库里");
    assert_eq!(
        (stored.amount_cents, stored.end_month),
        (yuan("900.00"), Some(tp("2027-03")))
    );
    assert_eq!(f.records(jia).len(), 1, "修改是改这一条，不是多一条");
    let log = f.audit(codes::audit::MODIFY, codes::entity::TAX_DEDUCTION);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].entity_id, id.0.to_string());
    assert_eq!(
        log[0].summary,
        "修改 测试甲（T0001）的扣除：住房贷款利息，税款所属期 2026-03 至 2027-03"
    );

    // 修改时不能换成另一个人
    let mut moved = f.stored(id).expect("在库里");
    moved.employee_id = yi;
    assert_eq!(
        message_of(f.save_err(&mut moved)),
        "修改时不能把扣除记录换成另一个人；要给别人登记请用「新增」"
    );

    // 提交上来带作废标记的：不采信，存的还是没作废的那一条
    let mut flagged = f.stored(id).expect("在库里");
    flagged.voided = true;
    f.save(&mut flagged);
    assert!(!flagged.voided);
    assert!(
        !f.stored(id).expect("在库里").voided,
        "作废只走 void_tax_deduction"
    );

    // 作废要原因
    let refused = f
        .service
        .void_tax_deduction(id, "   ")
        .expect_err("原因空着要被拒");
    assert_eq!(
        message_of(refused),
        "作废扣除记录要填写原因，原因会记进操作日志"
    );
    assert!(!f.stored(id).expect("在库里").voided, "被拒时没有作废");

    // 作废：只标作废，记录还在；原因两头的空白去掉；日志带原因、不写金额
    f.service
        .void_tax_deduction(id, "  测试：重复登记（编造） ")
        .expect("作废");
    let voided = f.stored(id).expect("作废了也还在库里，没有删除");
    assert!(voided.voided);
    assert_eq!(voided.amount_cents, yuan("900.00"), "作废不改别的");
    let log = f.audit(codes::audit::VOID, codes::entity::TAX_DEDUCTION);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].entity_id, id.0.to_string());
    assert_eq!(log[0].actor, BY);
    assert_eq!(
        log[0].summary,
        "作废 测试甲（T0001）的扣除：住房贷款利息，税款所属期 2026-03 至 2027-03；原因：测试：重复登记（编造）"
    );

    // 作废之后不能再作废、不能再改
    assert_eq!(
        message_of(
            f.service
                .void_tax_deduction(id, "再作废一次")
                .expect_err("已经作废")
        ),
        "这条扣除记录已经作废"
    );
    let mut edit = f.stored(id).expect("在库里");
    edit.note = "作废之后想改".to_string();
    assert_eq!(
        message_of(f.save_err(&mut edit)),
        "这条扣除记录已经作废，不能再修改"
    );

    // 要改的那一条、要作废的那一条不在库里
    let mut ghost = f.draft(jia, HOUSING_RENT, "1,500.00", "2026-03", None);
    ghost.id = TaxDeductionId(99_999);
    assert_eq!(
        message_of(f.save_err(&mut ghost)),
        "要修改的这条扣除记录在数据文件里找不到了，请关掉对话框重新打开"
    );
    assert_eq!(
        message_of(
            f.service
                .void_tax_deduction(TaxDeductionId(99_999), "x")
                .expect_err("")
        ),
        "要作废的这条扣除记录在数据文件里找不到了，请关掉对话框重新打开"
    );

    // 只有一期的、一直有效的记录，日志里的说法
    let mut single = f.draft(yi, CHILD_EDUCATION, "2,000.00", "2027-05", Some("2027-05"));
    f.save(&mut single);
    let mut forever = f.draft(yi, HOUSING_RENT, "1,500.00", "2027-05", None);
    f.save(&mut forever);
    f.service
        .void_tax_deduction(single.id, "测试：只有一期（编造）")
        .expect("作废");
    let log = f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION);
    assert_eq!(
        log[0].summary,
        "登记 测试乙（T0002）的扣除：住房租金，税款所属期 2027-05 起一直有效"
    );
    assert_eq!(
        log[1].summary,
        "登记 测试乙（T0002）的扣除：子女教育，税款所属期 2027-05"
    );
    let log = f.audit(codes::audit::VOID, codes::entity::TAX_DEDUCTION);
    assert_eq!(
        log[0].summary,
        "作废 测试乙（T0002）的扣除：子女教育，税款所属期 2027-05；原因：测试：只有一期（编造）"
    );

    // 列表里作废的那条还在
    let rows: Vec<TaxDeductionRow> = f.service.tax_deductions(Some(jia)).expect("取列表");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].record.voided);
}

// ---------- 扣除记录：追溯提示 ----------

/// 扣除记录的起始月落在已封账的税款所属期：照常保存，返回二期方案 5.6 的那句原句，不拦；已封账月份存的金额、月份记录都不变、
/// 不重算；编辑中的月份要重算，重算后本期少扣。整段都在期初累计数覆盖的范围里时不提示；起始月不晚于期初累计数截至月份、
/// 又伸到它之后的那一段要补扣，提示里多一句。
///
/// 已封账的月份在测试里直接改状态，没有写快照（封账的用例在 WP17）。编辑中的月份如果和它在同一个纳税年度、又排在它之后，
/// 装配个税累计时要读它的快照、算不出来；所以让编辑中的月份落在下一年的头一期（税款所属期 2027-01），累计从头起算、不依赖它。
#[test]
fn a_deduction_starting_in_a_closed_tax_period_returns_the_hint_without_blocking() {
    let f = Fixture::new("closed");
    f.seed_rules("2026-01");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);
    let bing = f.employee_in("T0003", "测试丙", None);
    for employee in [jia, yi, bing] {
        f.standard_in(employee);
    }

    // 2026-11：算过、封账（税款所属期 2026-12），乙在这个月不计发；2026-12：编辑中、算过（税款所属期 2027-01）
    let closed_month = "2026-11";
    let open_month = "2026-12";
    f.create(closed_month, "2026-12-10");
    f.service
        .set_included(
            pay(closed_month),
            yi,
            false,
            OFF_SECONDMENT,
            "测试：借调（编造）",
        )
        .expect("关掉乙在已封账月份的计发");
    let report = f
        .service
        .calculate_payroll(pay(closed_month))
        .expect("计算 2026-11");
    assert_eq!(report.problems, 0);
    f.close(closed_month, "2026-12-10 18:00:00");
    f.create(open_month, "2027-01-10");
    f.service
        .calculate_payroll(pay(open_month))
        .expect("计算 2026-12");
    let open_view = f.service.payroll(pay(open_month)).expect("取页面数据");
    assert!(open_view.problems.is_empty(), "{:?}", open_view.problems);
    assert!(!open_view.needs_recalc, "改之前编辑中月份的结果是最新的");

    let jia_cells = f.cells(closed_month, jia);
    // 甲每月应发 8,700.00，没有扣除：税 (8,700 − 5,000) × 3% = 111.00
    assert_eq!(
        f.amount_of(open_month, jia, pay_item::INCOME_TAX),
        Some(yuan("111.00")),
        "登记扣除之前"
    );
    let closed_before = f.period_of(closed_month);
    assert_eq!(closed_before.status, PeriodStatus::Closed);

    // 追溯登记：起始月就是已封账月份的税款所属期
    assert_eq!(
        TRACEBACK_HINT,
        "这段日期落在已封账的月份：已封账月份的工资不变，从当前编辑中的月份起按累计数补扣回来。"
    );
    let mut retro = f.draft(jia, CHILD_EDUCATION, "2,000.00", "2026-12", None);
    assert_eq!(
        f.save(&mut retro),
        vec![TRACEBACK_HINT.to_string()],
        "落在已封账的月份：照常保存，返回那句提示"
    );
    assert_ne!(retro.id.0, 0);
    assert_eq!(f.stored(retro.id).expect("在库里"), retro);
    assert_eq!(
        f.cells(closed_month, jia),
        jia_cells,
        "已封账月份存的金额不变"
    );
    assert_eq!(
        f.period_of(closed_month),
        closed_before,
        "已封账月份的记录不变"
    );
    assert!(
        !f.service
            .payroll(pay(closed_month))
            .expect("取已封账月份的页面数据")
            .needs_recalc,
        "已封账月份不重算"
    );

    // 编辑中的月份（下一年的第一期）本期认领这笔扣除：结果不是最新的了，重算后税变少
    assert!(
        f.service
            .payroll(pay(open_month))
            .expect("取页面数据")
            .needs_recalc,
        "改了扣除记录之后编辑中的月份要重算"
    );
    assert_eq!(
        f.amount_of(open_month, jia, pay_item::INCOME_TAX),
        Some(yuan("111.00")),
        "重算之前存的还是旧的数"
    );
    let report = f
        .service
        .calculate_payroll(pay(open_month))
        .expect("重算 2026-12");
    assert_eq!(report.problems, 0);
    assert_eq!(
        f.amount_of(open_month, jia, pay_item::INCOME_TAX),
        Some(yuan("51.00")),
        "(8,700 − 2,000 − 5,000) × 3% = 51.00"
    );
    assert_eq!(
        f.cells(closed_month, jia),
        jia_cells,
        "已封账月份存的金额仍不变"
    );

    // 那个月不计发的人（乙，借调）：不计发的月份也会补扣，照常提示
    let mut yi_retro = f.draft(yi, CHILD_EDUCATION, "2,000.00", "2026-12", None);
    assert_eq!(
        f.save(&mut yi_retro),
        vec![TRACEBACK_HINT.to_string()],
        "不计发的月份也算：装配累计数时不计发的月份照样把应扣的数累计进去"
    );

    // 截止在已封账月份的税款所属期之前：不提示
    let mut early = f.draft(
        jia,
        CONTINUING_EDUCATION,
        "400.00",
        "2026-09",
        Some("2026-11"),
    );
    assert_eq!(
        f.save(&mut early),
        Vec::<String>::new(),
        "截止在已封账的税款所属期之前"
    );

    // 已作废的月份不算：建 2027-01（税款所属期 2027-02）再作废，覆盖它的记录不提示
    let voided_month = "2027-01";
    f.create(voided_month, "2027-02-10");
    f.service
        .void_period(pay(voided_month), "测试：建错了（编造）")
        .expect("作废月份");
    let mut over_voided = f.draft(yi, HOUSING_RENT, "1,500.00", "2027-02", Some("2027-02"));
    assert_eq!(
        f.save(&mut over_voided),
        Vec::<String>::new(),
        "已作废的月份不算"
    );

    // 再封一个月 2027-02（税款所属期 2027-03；纳税年度 2027 从头起算，不依赖 2026 年那个没有快照的月份）
    let closed_2027 = "2027-02";
    f.create(closed_2027, "2027-03-10");
    let report = f
        .service
        .calculate_payroll(pay(closed_2027))
        .expect("计算 2027-02");
    assert_eq!(report.problems, 0);
    f.close(closed_2027, "2027-03-10 18:00:00");
    let closed_2027_before = f.period_of(closed_2027);

    // 月份都建完之后才登记的人（不在任何月份的名单里）：他的追溯不提示
    let ding = f.employee_in("T0004", "测试丁", None);
    let mut ding_retro = f.draft(ding, CHILD_EDUCATION, "2,000.00", "2026-12", None);
    assert_eq!(
        f.save(&mut ding_retro),
        Vec::<String>::new(),
        "不在名单里的人不算"
    );

    // 期初累计数截至 2027-01（还没录）：自 2027-03 起的一段落在已封账的 2027-02，提示
    let mut caught = f.draft(jia, HOUSING_LOAN, "1,000.00", "2027-03", Some("2027-03"));
    assert_eq!(f.save(&mut caught), vec![TRACEBACK_HINT.to_string()]);

    // 录了 2027 年度的期初累计数（截至 2027-01）：自 2027-01 起的一段伸到它之后——2027-03 那一期要补扣，
    // 2027-01 那一期期初数里已经算过，提示里多一句
    f.save_openings(2027, vec![zero_row(jia, "2027-01", 1)]);
    let mut spans = f.draft(jia, INFANT_CARE, "2,000.00", "2027-01", None);
    assert_eq!(
        f.save(&mut spans),
        vec![
            TRACEBACK_HINT.to_string(),
            inside_opening_hint(tp("2027-01"))
        ],
        "伸到期初累计数之后：补扣，并说明之前那一段不会补"
    );
    assert_eq!(
        inside_opening_hint(tp("2027-01")),
        "起始月不晚于 2027-01 的那一段期初数里已经算过，以扣缴端的数为准；要补请修改期初累计数"
    );
    // 起始月就是期初累计数截至月份的下一期：只补那一句
    let mut after_opening = f.draft(jia, ELDERLY_SUPPORT, "1,500.00", "2027-02", None);
    assert_eq!(f.save(&mut after_opening), vec![TRACEBACK_HINT.to_string()]);

    // 录了 2026 年度的期初累计数（截至 2026-12，已封账的 2026-11 的税款所属期就是它）
    f.save_openings(
        2026,
        vec![zero_row(jia, "2026-12", 12), zero_row(bing, "2026-12", 12)],
    );
    // 整段都不晚于期初累计数的截至月份：期初数里已经算过，不补扣、不提示
    let mut inside = f.draft(bing, OTHER_KIND, "300.00", "2026-10", Some("2026-12"));
    assert_eq!(
        f.save(&mut inside),
        Vec::<String>::new(),
        "整段都不晚于期初累计数的截至月份：期初数里已经算过，不补扣、不提示"
    );
    // 甲的一条从 2026-10 起一直有效：2026 年的那一段在 2026 年度的期初数里，2027-03 那一期晚于 2027 年度的期初数
    // （截至 2027-01）、要补扣——补扣的那句在前，说明"之前那一段不补"的那句在后，指的是最晚的那一期
    let mut across = f.draft(jia, OTHER_KIND, "300.00", "2026-10", None);
    assert_eq!(
        f.save(&mut across),
        vec![
            TRACEBACK_HINT.to_string(),
            inside_opening_hint(tp("2027-01"))
        ],
        "跨年度、两年度都有期初数：取最晚的截至月份"
    );

    assert_eq!(
        f.cells(closed_month, jia),
        jia_cells,
        "已封账月份存的金额始终不变"
    );
    assert_eq!(f.period_of(closed_month), closed_before);
    assert_eq!(
        f.period_of(closed_2027),
        closed_2027_before,
        "第二个已封账月份的记录不变"
    );
}

/// 借调、停薪留职这类期间（那几期已封账、本人不计发）补报的扣除：人在名单里，装配累计数时不计发的月份照样把那一期应扣的数
/// 累计进去，编辑中的月份会补扣——所以登记时同样给追溯提示，不能因为那个月不计发就不提示（存储与服务分册 4.4 的条件里
/// 没有"计发"；`input.rs` 的 3.4 第 4 步"不计发的月份也算"）。
///
/// 要看到补扣，编辑中的月份得和已封账的月份在同一个纳税年度、排在它之后。已封账的那个月这个人不计发，装配时不读它的快照
/// （读快照的只有计发的人；测试里直接改状态封的账没有快照），所以算得出来。
#[test]
fn a_person_not_paid_in_a_closed_month_still_gets_the_catch_up_hint() {
    let f = Fixture::new("not_paid");
    f.seed_rules("2026-01");
    let yi = f.employee_in("T0002", "测试乙", None);
    f.standard_in_with(yi, "360,000.00");

    // 2026-10：算过、封账（税款所属期 2026-11），乙这个月不计发（借调）
    let closed_month = "2026-10";
    let open_month = "2026-12";
    f.create(closed_month, "2026-11-10");
    f.service
        .set_included(
            pay(closed_month),
            yi,
            false,
            OFF_SECONDMENT,
            "测试：借调（编造）",
        )
        .expect("关掉乙在已封账月份的计发");
    let report = f
        .service
        .calculate_payroll(pay(closed_month))
        .expect("计算 2026-10");
    assert_eq!(report.problems, 0);
    f.close(closed_month, "2026-11-10 18:00:00");
    let closed_before = f.period_of(closed_month);
    let yi_cells = f.cells(closed_month, yi);

    // 2026-12：乙回来上班、计发，编辑中、算过。年度薪酬 360,000.00 → 固定工资 12,000.00 + 预发绩效 5,400.00 = 应发 17,400.00；
    // 任职 2 个月（11 月不计发也算在名单里）、减除费用 10,000.00：(17,400 − 10,000) × 3% = 222.00
    f.create(open_month, "2026-12-10");
    let report = f
        .service
        .calculate_payroll(pay(open_month))
        .expect("计算 2026-12");
    assert_eq!(report.problems, 0);
    assert!(!f.member_row(closed_month, yi).expect("在名单里").included);
    assert_eq!(
        f.amount_of(open_month, yi, pay_item::INCOME_TAX),
        Some(yuan("222.00")),
        "登记扣除之前"
    );

    // 借调期间补报的扣除，起始月就是已封账月份的税款所属期：照常提示，不拦
    let mut retro = f.draft(yi, CHILD_EDUCATION, "2,000.00", "2026-11", None);
    assert_eq!(
        f.save(&mut retro),
        vec![TRACEBACK_HINT.to_string()],
        "不计发的月份也会补扣，照常提示"
    );
    assert_eq!(
        f.cells(closed_month, yi),
        yi_cells,
        "已封账月份存的金额不变"
    );
    assert_eq!(
        f.period_of(closed_month),
        closed_before,
        "已封账月份的记录不变"
    );

    // 编辑中的月份重算后：11 月那一期应扣的 2,000.00 补进了累计数，本期又认领 2,000.00
    // (17,400 − 4,000 − 10,000) × 3% = 102.00
    assert!(
        f.service
            .payroll(pay(open_month))
            .expect("取页面数据")
            .needs_recalc,
        "改了扣除记录之后编辑中的月份要重算"
    );
    let report = f
        .service
        .calculate_payroll(pay(open_month))
        .expect("重算 2026-12");
    assert_eq!(report.problems, 0);
    assert_eq!(
        f.amount_of(open_month, yi, pay_item::INCOME_TAX),
        Some(yuan("102.00")),
        "11 月那一期不计发，照样按应扣补回来"
    );
    assert_eq!(
        f.cells(closed_month, yi),
        yi_cells,
        "已封账月份存的金额仍不变"
    );

    // 根本不在名单里的人（月份都建完之后才登记的）：没有可补扣的月份，不提示
    let ding = f.employee_in("T0004", "测试丁", None);
    let mut ding_retro = f.draft(ding, CHILD_EDUCATION, "2,000.00", "2026-11", None);
    assert_eq!(
        f.save(&mut ding_retro),
        Vec::<String>::new(),
        "不在名单里的人不算"
    );
}

// ---------- 扣除记录：列表、参考标准 ----------

/// 扣除记录的列表带工号、姓名、部门名称；含作废的；给了人就只列这个人的。
#[test]
fn tax_deduction_rows_carry_employee_number_name_and_department() {
    let f = Fixture::new("rows");
    let departments = f.departments(&[("CW", "财务部", 1), ("XS", "销售部", 2)]);
    let jia = f.employee_in("T0001", "测试甲", Some(departments[0]));
    let yi = f.employee_in("T0002", "测试乙", None);

    let mut jia_first = f.draft(jia, HOUSING_LOAN, "1,000.00", "2026-03", None);
    f.save(&mut jia_first);
    let mut jia_second = f.draft(jia, CHILD_EDUCATION, "2,000.00", "2027-01", None);
    f.save(&mut jia_second);
    let mut yi_rent = f.draft(yi, HOUSING_RENT, "1,500.00", "2026-06", Some("2027-05"));
    f.save(&mut yi_rent);
    f.service
        .void_tax_deduction(jia_second.id, "测试：登记错了（编造）")
        .expect("作废");

    let rows: Vec<TaxDeductionRow> = f.service.tax_deductions(None).expect("取列表");
    assert_eq!(rows.len(), 3, "作废的也列出来");
    assert_eq!(
        rows.iter()
            .map(|row| (
                row.employee_no.as_str(),
                row.name.as_str(),
                row.department.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            ("T0001", "测试甲", "财务部"),
            ("T0001", "测试甲", "财务部"),
            ("T0002", "测试乙", ""),
        ],
        "按员工、起始月份排列"
    );
    assert_eq!(rows[0].record, jia_first);
    // 第二条后来作废了：列表里还是那一条，只是带着作废标记
    assert_eq!(
        rows[1].record,
        TaxDeduction {
            voided: true,
            ..jia_second.clone()
        }
    );
    assert!(rows[1].record.voided);
    assert_eq!(rows[2].record, yi_rent);

    let rows: Vec<TaxDeductionRow> = f.service.tax_deductions(Some(jia)).expect("取列表");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.record.employee_id == jia));
    assert!(
        rows.iter()
            .all(|row| row.employee_no == "T0001" && row.name == "测试甲")
    );
}

/// 每月金额超过参考标准（参考标准按起始的税款所属期取那一期有效的一版）：照常保存，返回一句提醒；等于、低于不提醒；
/// 参考标准没有版本、或者那一版里没有这一种时不比、不提醒。提醒里写明标准和填的数，日志里不写金额。
#[test]
fn an_amount_above_the_reference_standard_warns_but_saves() {
    let f = Fixture::new("standard");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);
    let bing = f.employee_in("T0003", "测试丙", None);

    // 参考标准一个版本都没有：不比、不提醒
    let mut no_rules = f.draft(jia, HOUSING_RENT, "9,999.00", "2026-03", None);
    assert_eq!(
        f.save(&mut no_rules),
        Vec::<String>::new(),
        "没有参考标准就不提醒"
    );

    f.seed_rules("2026-01");
    let mut over = f.draft(yi, HOUSING_RENT, "2,000.00", "2026-06", None);
    assert_eq!(
        f.save(&mut over),
        vec![
            "「住房租金」的现行参考标准是每月 1,500.00 元，你填的是 2,000.00 元，请核对"
                .to_string()
        ],
        "超过参考标准：提醒、不拦"
    );
    assert_ne!(over.id.0, 0, "照常保存");
    assert_eq!(
        f.stored(over.id).expect("在库里").amount_cents,
        yuan("2,000.00")
    );

    let mut equal = f.draft(yi, HOUSING_LOAN, "1,000.00", "2026-06", None);
    assert_eq!(
        f.save(&mut equal),
        Vec::<String>::new(),
        "等于参考标准不提醒"
    );
    let mut under = f.draft(yi, CHILD_EDUCATION, "1,000.00", "2026-06", None);
    assert_eq!(
        f.save(&mut under),
        Vec::<String>::new(),
        "低于参考标准不提醒"
    );

    // 2027-03 起换了一版（编造的数：子女教育 1,500.00、住房租金 1,100.00，没有住房贷款利息）：按起始的税款所属期取那一期的一版
    let standards_2027 = r#"[{"kind":"child_education","monthly":"1500.00","note":"测试：编造的一版"},{"kind":"housing_rent","monthly":"1100.00","note":""}]"#;
    f.seed_rule(keys::DEDUCTION_STANDARDS, "2027-03", standards_2027);
    // 2027-02 起的按旧的一版比（子女教育 2,000.00）：1,800.00 不提醒
    let mut before_change = f.draft(bing, CHILD_EDUCATION, "1,800.00", "2027-02", None);
    assert_eq!(
        f.save(&mut before_change),
        Vec::<String>::new(),
        "旧的一版是 2,000.00"
    );
    // 2027-04 起的按新的一版比（住房租金 1,100.00）：1,200.00 提醒
    let mut after_change = f.draft(bing, HOUSING_RENT, "1,200.00", "2027-04", None);
    assert_eq!(
        f.save(&mut after_change),
        vec![
            "「住房租金」的现行参考标准是每月 1,100.00 元，你填的是 1,200.00 元，请核对"
                .to_string()
        ],
        "新的一版是 1,100.00"
    );
    // 新的一版里没有住房贷款利息这一种：不比、不提醒
    let mut not_listed = f.draft(bing, HOUSING_LOAN, "9,000.00", "2027-04", None);
    assert_eq!(
        f.save(&mut not_listed),
        Vec::<String>::new(),
        "那一版里没有这一种就不比"
    );

    for entry in f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION) {
        for amount in ["2,000.00", "1,200.00", "9,000.00", "9,999.00"] {
            assert!(
                !entry.summary.contains(amount),
                "日志里不写金额：{}",
                entry.summary
            );
        }
    }
}

// ---------- 期初累计数 ----------

/// 期初累计数同一年再保存只改清单里有的人：没列的人不动；改的是同一条（编号不变）；清单里同一个人出现两次时后者为准；
/// 年度、来源、编号由服务层定；每次保存记一条日志（不写金额）；清单是空的就什么都不做。
#[test]
fn saving_openings_again_only_touches_people_in_the_list() {
    let f = Fixture::new("resave");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);
    let bing = f.employee_in("T0003", "测试丙", None);
    f.seed_tax_rules("2026-01");
    assert!(
        f.service
            .tax_openings(2026)
            .expect("取期初累计数")
            .is_empty()
    );

    let report = f.save_openings(
        2026,
        vec![
            opening_row(
                jia,
                "2026-11",
                11,
                "100,000.00",
                "6,000.00",
                "10,000.00",
                "300.00",
            ),
            zero_row(yi, "2026-11", 11),
        ],
    );
    assert_eq!(
        report,
        TaxOpeningReport {
            written: 2,
            warnings: Vec::new()
        }
    );
    let jia_first = f.opening(jia, 2026).expect("甲有了");
    let yi_first = f.opening(yi, 2026).expect("乙有了");
    assert_ne!(jia_first.id.0, 0);
    assert_ne!(jia_first.id.0, 4_242, "编号是库里给的，不是调用方填的那个");
    assert_ne!(jia_first.id, yi_first.id, "两个人的不是同一条");

    // 第二次只保存丙：甲、乙的那两条一个字都不动
    let report = f.save_openings(2026, vec![zero_row(bing, "2026-05", 5)]);
    assert_eq!(report.written, 1);
    assert_eq!(
        f.opening(jia, 2026),
        Some(jia_first.clone()),
        "清单里没有的人不动"
    );
    assert_eq!(
        f.opening(yi, 2026),
        Some(yi_first.clone()),
        "清单里没有的人不动"
    );
    let bing_first = f.opening(bing, 2026).expect("丙有了");
    assert_eq!(
        bing_first.as_of_month,
        tp("2026-05"),
        "每一行的截至月份可以不一样"
    );
    assert_eq!(bing_first.months_employed, 5);

    // 第三次改甲：还是那一条（编号不变），数变了
    let report = f.save_openings(
        2026,
        vec![opening_row(
            jia,
            "2026-11",
            11,
            "120,000.00",
            "6,000.00",
            "10,000.00",
            "480.00",
        )],
    );
    assert_eq!(report.written, 1);
    let jia_third = f.opening(jia, 2026).expect("甲还是有一条");
    assert_eq!(jia_third.id, jia_first.id, "改的是同一条");
    assert_eq!(jia_third.cumulative_income_cents, yuan("120,000.00"));
    assert_eq!(jia_third.cumulative_tax_cents, yuan("480.00"));
    assert_eq!(f.opening(yi, 2026), Some(yi_first.clone()));
    assert_eq!(f.opening(bing, 2026), Some(bing_first.clone()));
    let all = f.service.tax_openings(2026).expect("取期初累计数");
    assert_eq!(all.len(), 3, "一人一年一条");
    assert!(
        f.service
            .tax_openings(2027)
            .expect("取期初累计数")
            .is_empty(),
        "别的年度不受影响"
    );

    // 清单里同一个人出现两次：后者为准，只算一人
    let report = f.save_openings(
        2026,
        vec![zero_row(yi, "2026-11", 3), zero_row(yi, "2026-11", 7)],
    );
    assert_eq!(report.written, 1, "同一个人出现两次算一人");
    assert_eq!(
        f.opening(yi, 2026).expect("乙还是有一条").months_employed,
        7,
        "后者为准"
    );
    assert_eq!(f.opening(yi, 2026).expect("").id, yi_first.id);
    assert_eq!(f.service.tax_openings(2026).expect("取期初累计数").len(), 3);

    // 年度、来源以服务层为准（调用方填的是 1999、imported）
    let stored = f.opening(jia, 2026).expect("在库里");
    assert_eq!((stored.tax_year, stored.source.as_str()), (2026, "typed"));
    assert!(!stored.source.is_empty());

    // 清单是空的：什么都不做、不记日志
    let logs_before = f
        .audit(codes::audit::MODIFY, codes::entity::TAX_OPENING)
        .len();
    let report = f.save_openings(2026, Vec::new());
    assert_eq!(
        report,
        TaxOpeningReport {
            written: 0,
            warnings: Vec::new()
        }
    );
    assert_eq!(
        f.audit(codes::audit::MODIFY, codes::entity::TAX_OPENING)
            .len(),
        logs_before
    );

    // 日志：一年一条（每次保存一条），对象编号是年度，写明几人，不写金额
    let log = f.audit(codes::audit::MODIFY, codes::entity::TAX_OPENING);
    assert_eq!(log.len(), 4);
    assert_eq!(log[3].summary, "保存 2026 年度个税期初累计数：2 人（录入）");
    assert_eq!(log[2].summary, "保存 2026 年度个税期初累计数：1 人（录入）");
    assert_eq!(log[1].summary, "保存 2026 年度个税期初累计数：1 人（录入）");
    assert_eq!(log[0].summary, "保存 2026 年度个税期初累计数：1 人（录入）");
    for entry in &log {
        assert_eq!(entry.entity_id, "2026", "对象编号是年度");
        assert_eq!(entry.actor, BY);
        assert!(entry.changed_fields.is_empty());
        assert!(
            !entry.summary.contains("100,000.00") && !entry.summary.contains("300.00"),
            "日志里不写金额：{}",
            entry.summary
        );
    }
    let before = clock::now_text();
    f.save_openings(2027, vec![zero_row(jia, "2027-03", 3)]);
    let after = clock::now_text();
    let log = f.audit(codes::audit::MODIFY, codes::entity::TAX_OPENING);
    assert_eq!(log[0].entity_id, "2027");
    assert!(
        before <= log[0].acted_at && log[0].acted_at <= after,
        "日志时间是保存那一刻：{before} / {} / {after}",
        log[0].acted_at
    );
}

/// 有一行过不了领域层的 `check_opening`（截至月份不在这一年度、月份数超过、累计金额为负各一种）就整批不写，连没出错的那一行
/// 也不写；被拒时每一条的 `field` 是那个人的工号、文字以"某（工号）："开头、后面是领域层的原句；两个人同时出错就是两条。
#[test]
fn openings_that_fail_check_opening_are_refused_and_nothing_is_written() {
    let f = Fixture::new("refused");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);
    let bing = f.employee_in("T0003", "测试丙", None);
    f.seed_tax_rules("2026-01");

    // 截至月份不在这一年度
    let error = f.save_openings_err(2026, vec![zero_row(jia, "2027-05", 5)]);
    let problem = single_issue(error);
    assert_eq!(problem.field, Some("T0001"), "field 是那个人的工号");
    assert_eq!(
        problem.message,
        "测试甲（T0001）：期初累计数截至 2027-05，不在 2026 纳税年度里：截至月份和纳税年度要填同一年，请核对"
    );

    // 月份数超过截至月份当年过的月份数
    let problem = single_issue(f.save_openings_err(2026, vec![zero_row(jia, "2026-01", 2)]));
    assert_eq!(problem.field, Some("T0001"));
    assert_eq!(
        problem.message,
        "测试甲（T0001）：任职受雇月份数（2）超过截至月份 2026-01 当年过的月份数（1），请核对"
    );

    // 累计金额为负（四项里任何一项）
    for (income, special, extra, tax) in [
        ("-0.01", "0.00", "0.00", "0.00"),
        ("0.00", "-0.01", "0.00", "0.00"),
        ("0.00", "0.00", "-0.01", "0.00"),
        ("0.00", "0.00", "0.00", "-0.01"),
    ] {
        let row = opening_row(jia, "2026-05", 5, income, special, extra, tax);
        let problem = single_issue(f.save_openings_err(2026, vec![row]));
        assert_eq!(problem.field, Some("T0001"));
        assert_eq!(
            problem.message,
            "测试甲（T0001）：期初累计数里有一项累计金额是负数，请核对"
        );
    }

    // 两个人同时出错：两条，各带各的工号和名字
    let error = f.save_openings_err(
        2026,
        vec![
            zero_row(bing, "2026-11", 11),
            opening_row(jia, "2026-11", 11, "-1.00", "0.00", "0.00", "0.00"),
            zero_row(yi, "2026-01", 12),
        ],
    );
    let problems = issues_of(error);
    assert_eq!(problems.len(), 2, "两个人同时出错就是两条：{problems:?}");
    assert_eq!(problems[0].field, Some("T0001"));
    assert!(
        problems[0].message.starts_with("测试甲（T0001）："),
        "{}",
        problems[0].message
    );
    assert_eq!(problems[1].field, Some("T0002"));
    assert!(
        problems[1].message.starts_with("测试乙（T0002）："),
        "{}",
        problems[1].message
    );
    assert!(
        problems[1].message.contains("任职受雇月份数（12）超过"),
        "{}",
        problems[1].message
    );

    // 整批不写：没出错的那一行（丙）也不写，日志也没有
    assert!(
        f.service
            .tax_openings(2026)
            .expect("取期初累计数")
            .is_empty(),
        "整批不写"
    );
    assert_eq!(
        f.audit(codes::audit::MODIFY, codes::entity::TAX_OPENING)
            .len(),
        0
    );

    // 员工不存在、员工作废：也都是整批不写
    let ghost = f.save_openings_err(2026, vec![zero_row(EmployeeId(99_999), "2026-11", 11)]);
    let problem = single_issue(ghost);
    assert_eq!(problem.field, Some(FIELD_TAX_OPENING), "档案不在，指不到人");
    assert_eq!(
        problem.message,
        "员工编号 99999（档案不存在）：不能登记期初累计数；请把这个人从清单里去掉"
    );
    let voided = f.employee_in("T0004", "测试丁", None);
    f.void_employee(voided);
    let problem = single_issue(f.save_openings_err(2026, vec![zero_row(voided, "2026-11", 11)]));
    assert_eq!(problem.field, Some("T0004"));
    assert_eq!(
        problem.message,
        "测试丁（T0004）：档案已经作废，不能再登记期初累计数；请把这个人从清单里去掉"
    );
    assert!(
        f.service
            .tax_openings(2026)
            .expect("取期初累计数")
            .is_empty()
    );
}

/// 核对期初累计数用的个税参数按它截至的那一期取，不是现行的：截至 2025-12 的期初数用税款所属期 2025-12 那一期的减除费用和
/// 预扣率表核对。别的工资规则一版都没有也不影响保存和核对；那一期的版本读不出来时用参考值，提醒文字后面注明。
#[test]
fn openings_are_checked_with_the_tax_params_of_the_month_they_stop_at() {
    let f = Fixture::new("params");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);
    let bing = f.employee_in("T0003", "测试丙", None);

    // 只登两个个税键（别的工资规则一版都没有）：2025 年减除费用 5,000.00，2026 年起改成 10,000.00（编造的一版，用来看取的是哪一期）
    let table = pay_rule::default_value(keys::WITHHOLDING_TABLE).expect("预扣率表的参考值");
    f.seed_rule(keys::BASIC_DEDUCTION, "2025-01", "5000.00");
    f.seed_rule(keys::WITHHOLDING_TABLE, "2025-01", table);
    f.seed_rule(keys::BASIC_DEDUCTION, "2026-01", "10000.00");

    // 截至 2025-12、任职 12 个月、累计收入 100,000.00、已预扣 1,400.00：
    // 按 2025-12 那一期（减除费用 5,000.00 × 12 = 60,000.00）：应纳税所得额 40,000.00 → 40,000 × 10% − 2,520 = 1,480.00，1,400 不比它多；
    // 按现行（2026 年起 10,000.00 × 12 = 120,000.00）：应纳税所得额是负的 → 税 0，1,400 就"还多"了。
    let report = f.save_openings(
        2025,
        vec![opening_row(
            jia,
            "2025-12",
            12,
            "100,000.00",
            "0.00",
            "0.00",
            "1,400.00",
        )],
    );
    assert_eq!(
        report,
        TaxOpeningReport {
            written: 1,
            warnings: Vec::new()
        },
        "按截至那一期的参数核对，没有提醒"
    );
    assert!(f.opening(jia, 2025).is_some(), "别的工资规则缺了照样保存");

    // 同一个人已预扣 1,500.00：比 1,480.00 多，提醒（参数是库里的，不注明参考值）
    let report = f.save_openings(
        2025,
        vec![opening_row(
            jia,
            "2025-12",
            12,
            "100,000.00",
            "0.00",
            "0.00",
            "1,500.00",
        )],
    );
    assert_eq!(
        report.warnings,
        vec![f.warning(jia, "T0001", "测试甲", MORE_TAX_WARNING)]
    );
    assert!(!report.warnings[0].message.contains(REFERENCE_PARAMS_NOTE));

    // 截至 2026-06 的用 2026 年那一版（减除费用 10,000.00）：任职 6 个月，累计收入 100,000.00，
    // 减除费用 60,000.00 → 应纳税所得额 40,000.00 → 1,480.00；已预扣 1,500.00 就"还多"
    let report = f.save_openings(
        2026,
        vec![opening_row(
            yi,
            "2026-06",
            6,
            "100,000.00",
            "0.00",
            "0.00",
            "1,500.00",
        )],
    );
    assert_eq!(
        report.warnings,
        vec![f.warning(yi, "T0002", "测试乙", MORE_TAX_WARNING)]
    );

    // 那一期的版本读不出来（绕过校验直接写进去的一版）：改用参考值核对，提醒文字后面注明
    f.seed_rule(keys::BASIC_DEDUCTION, "2027-01", "五千");
    f.seed_rule(keys::WITHHOLDING_TABLE, "2027-01", table);
    let report = f.save_openings(
        2027,
        vec![opening_row(
            bing,
            "2027-05",
            5,
            "52,800.00",
            "6,468.00",
            "6,000.00",
            "600.00",
        )],
    );
    assert_eq!(report.written, 1, "读不出来也照常保存");
    assert_eq!(
        report.warnings,
        vec![f.warning(
            bing,
            "T0003",
            "测试丙",
            &format!("{MORE_TAX_WARNING}{REFERENCE_PARAMS_NOTE}")
        )],
        "按参考值算的提醒带着注明"
    );
    assert!(report.warnings[0].message.contains("按参考的个税参数算的"));
    assert!(f.opening(bing, 2027).is_some());
}

/// 库里个税参数一个版本都没有：`check_opening` 照样被调（用参考值拼的参数）——负数、错年度、月份数超的期初累计数照样被拒；
/// "比按累计收入算出来的还多"那条提醒按参考值算，文字后面带"按参考的个税参数算的"；和参数无关的那条提醒不注明。
#[test]
fn without_any_tax_params_openings_are_still_checked_with_the_reference_values() {
    let f = Fixture::new("reference");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);

    // 三条不能保存的错误照样拦住
    let problem = single_issue(f.save_openings_err(2026, vec![zero_row(jia, "2027-05", 5)]));
    assert_eq!(problem.field, Some("T0001"));
    assert!(
        problem.message.contains("不在 2026 纳税年度里"),
        "{}",
        problem.message
    );
    let problem = single_issue(f.save_openings_err(2026, vec![zero_row(jia, "2026-01", 2)]));
    assert!(
        problem.message.contains("任职受雇月份数（2）超过"),
        "{}",
        problem.message
    );
    let problem = single_issue(f.save_openings_err(
        2026,
        vec![opening_row(
            jia, "2026-05", 5, "-1.00", "0.00", "0.00", "0.00",
        )],
    ));
    assert!(
        problem.message.contains("累计金额是负数"),
        "{}",
        problem.message
    );
    assert!(
        f.service
            .tax_openings(2026)
            .expect("取期初累计数")
            .is_empty()
    );

    // 提醒按参考值算，文字后面注明
    let report = f.save_openings(
        2026,
        vec![opening_row(
            jia,
            "2026-05",
            5,
            "52,800.00",
            "6,468.00",
            "6,000.00",
            "600.00",
        )],
    );
    assert_eq!(report.written, 1);
    assert_eq!(
        report.warnings,
        vec![f.warning(
            jia,
            "T0001",
            "测试甲",
            &format!("{MORE_TAX_WARNING}{REFERENCE_PARAMS_NOTE}")
        )]
    );
    assert!(
        report.warnings[0]
            .message
            .ends_with("按参考的个税参数算的，工资规则里还没有设置截至那一期的个税参数）"),
        "{}",
        report.warnings[0].message
    );
    assert!(f.opening(jia, 2026).is_some(), "没有被参数拦住，照常保存");

    // 和参数无关的那条提醒不注明
    let report = f.save_openings(
        2026,
        vec![opening_row(
            yi,
            "2026-05",
            0,
            "17,600.00",
            "0.00",
            "0.00",
            "0.00",
        )],
    );
    assert_eq!(
        report.warnings,
        vec![f.warning(yi, "T0002", "测试乙", ZERO_MONTHS_WARNING)]
    );
    assert!(!report.warnings[0].message.contains("按参考的个税参数算的"));

    // 只有两个键里的一个有版本：另一个用参考值，提醒照样注明
    f.seed_rule(keys::BASIC_DEDUCTION, "2026-01", "5000.00");
    let report = f.save_openings(
        2026,
        vec![opening_row(
            yi,
            "2026-05",
            5,
            "52,800.00",
            "6,468.00",
            "6,000.00",
            "600.00",
        )],
    );
    assert!(
        report.warnings[0].message.contains(REFERENCE_PARAMS_NOTE),
        "{}",
        report.warnings[0].message
    );
}

/// 已预扣税额比按累计算的还多（领域分册 4.4 的那组数：已预扣 600.00 而按累计算只有 459.96）：保存成功，返回的提醒里是带工号、
/// 姓名的 `TaxOpeningWarning`，文字含"还多"；恰好等于时不提醒；月份数是 0 而累计收入不为 0 是另一条提醒。
#[test]
fn an_opening_with_more_tax_than_its_income_justifies_is_saved_with_a_warning() {
    let f = Fixture::new("warning");
    let jia = f.employee_in("T0001", "测试甲", None);
    f.seed_tax_rules("2026-01");

    // 截至 2027-05、任职 5 个月：减除费用 25,000.00，应纳税所得额 52,800 − 6,468 − 6,000 − 25,000 = 15,332.00 → 3% = 459.96
    let report = f.save_openings(
        2027,
        vec![opening_row(
            jia,
            "2027-05",
            5,
            "52,800.00",
            "6,468.00",
            "6,000.00",
            "600.00",
        )],
    );
    assert_eq!(report.written, 1, "提醒不拦");
    assert_eq!(report.warnings.len(), 1);
    let warning = &report.warnings[0];
    assert_eq!(warning.employee, jia);
    assert_eq!(warning.employee_no, "T0001");
    assert_eq!(warning.name, "测试甲");
    assert!(warning.message.contains("还多"), "{}", warning.message);
    assert_eq!(
        report.warnings,
        vec![f.warning(jia, "T0001", "测试甲", MORE_TAX_WARNING)]
    );
    let stored = f.opening(jia, 2027).expect("保存成功了");
    assert_eq!(
        (
            stored.tax_year,
            stored.as_of_month,
            stored.cumulative_income_cents,
            stored.cumulative_special_deduction_cents,
            stored.cumulative_extra_deduction_cents,
            stored.cumulative_tax_cents,
            stored.months_employed,
            stored.source.as_str(),
        ),
        (
            2027,
            tp("2027-05"),
            yuan("52,800.00"),
            yuan("6,468.00"),
            yuan("6,000.00"),
            yuan("600.00"),
            5,
            "typed",
        )
    );
    let log = f.audit(codes::audit::MODIFY, codes::entity::TAX_OPENING);
    assert_eq!(log[0].summary, "保存 2027 年度个税期初累计数：1 人（录入）");

    // 恰好等于按累计算的数：不提醒
    let report = f.save_openings(
        2027,
        vec![opening_row(
            jia,
            "2027-05",
            5,
            "52,800.00",
            "6,468.00",
            "6,000.00",
            "459.96",
        )],
    );
    assert_eq!(
        report,
        TaxOpeningReport {
            written: 1,
            warnings: Vec::new()
        }
    );

    // 月份数是 0 而累计收入不为 0
    let report = f.save_openings(
        2027,
        vec![opening_row(
            jia,
            "2027-05",
            0,
            "17,600.00",
            "0.00",
            "0.00",
            "0.00",
        )],
    );
    assert_eq!(
        report.warnings,
        vec![f.warning(jia, "T0001", "测试甲", ZERO_MONTHS_WARNING)]
    );
    assert_eq!(report.written, 1);
    assert_eq!(
        f.service.tax_openings(2027).expect("取期初累计数").len(),
        1,
        "还是那一条"
    );

    // 月份数是 0、累计收入也是 0：什么都不提醒
    let report = f.save_openings(2027, vec![zero_row(jia, "2027-05", 0)]);
    assert_eq!(
        report,
        TaxOpeningReport {
            written: 1,
            warnings: Vec::new()
        }
    );
}

/// 小向导的默认值：每个没作废的员工一条，带工号、姓名、部门；任职受雇月份数从 max(本纳税年度 1 月, 最初入职月份) 数到截至月份
/// （1 月入职、截至 5 月估 5；10 月入职、截至 5 月估 0），不超过截至月份的月份数；估出来的数原样保存不被 `check_opening` 拒；
/// 已录过的人 `recorded = true`。
#[test]
fn default_months_follow_the_entry_date_and_pass_check_opening() {
    let f = Fixture::new("drafts");
    let departments = f.departments(&[("CW", "财务部", 1)]);
    // 2015 年就入职；2027-01 入职；2027-10 入职；没有入职日期
    let jia = f.employee("T0001", "测试甲", Some(departments[0]), Some("2015-07-01"));
    let yi = f.employee("T0002", "测试乙", None, Some("2027-01-15"));
    let bing = f.employee("T0003", "测试丙", None, Some("2027-10-05"));
    let ding = f.employee("T0004", "测试丁", None, None);
    // 作废的人不列
    let wu = f.employee_in("T0005", "测试戊", None);
    f.void_employee(wu);

    let drafts = f.drafts(2027, "2027-05");
    assert_eq!(drafts.len(), 4, "每个没作废的员工一条");
    assert_eq!(
        drafts
            .iter()
            .map(|draft| (
                draft.employee,
                draft.employee_no.as_str(),
                draft.name.as_str(),
                draft.department.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            (jia, "T0001", "测试甲", "财务部"),
            (yi, "T0002", "测试乙", ""),
            (bing, "T0003", "测试丙", ""),
            (ding, "T0004", "测试丁", ""),
        ],
        "按工号排列，带工号、姓名、部门"
    );
    let months = |drafts: &[TaxOpeningDraft]| -> Vec<u32> {
        drafts
            .iter()
            .map(|draft| draft.months_employed_default)
            .collect()
    };
    assert_eq!(
        months(&drafts),
        [5, 5, 0, 5],
        "2015 年和 1 月入职的估 5，10 月入职的估 0，没有入职日期的当年初就在"
    );
    assert!(
        drafts
            .iter()
            .all(|draft| draft.months_employed_default <= 5),
        "不超过截至月份的月份数"
    );
    assert!(drafts.iter().all(|draft| !draft.recorded), "还没录过");

    // 截至 2027-03：1 月入职的估 3，10 月入职的还是 0
    assert_eq!(months(&f.drafts(2027, "2027-03")), [3, 3, 0, 3]);
    // 截至 2027-12：1 月入职的估 12，10 月入职的估 3
    assert_eq!(months(&f.drafts(2027, "2027-12")), [12, 12, 3, 12]);
    // 年初之前入职、在别的年度：2026 年度全年都在
    assert_eq!(months(&f.drafts(2026, "2026-12")), [12, 0, 0, 12]);

    // 估出来的数原样保存，不被领域层的 check_opening 拒
    let rows = drafts
        .iter()
        .map(|draft| zero_row(draft.employee, "2027-05", draft.months_employed_default))
        .collect();
    let report = f.save_openings(2027, rows);
    assert_eq!(
        report,
        TaxOpeningReport {
            written: 4,
            warnings: Vec::new()
        }
    );
    let stored = f.opening(bing, 2027).expect("月份数估成 0 的也保存了");
    assert_eq!(stored.months_employed, 0);

    // 已录过的标出来；别的年度不受影响
    let drafts = f.drafts(2027, "2027-05");
    assert!(drafts.iter().all(|draft| draft.recorded), "这一年录过了");
    assert_eq!(months(&drafts), [5, 5, 0, 5], "录过了默认值照旧给");
    assert!(
        f.drafts(2026, "2026-12")
            .iter()
            .all(|draft| !draft.recorded)
    );
}
