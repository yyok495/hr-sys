//! WP12 的验收：薪酬标准的用例（`hr_app::pay::standards`）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、部门、参数用 `hr-storage` 的仓储函数直接写进同一个数据文件
//! （编造的数据）；要放到"修改 / 作废"路上的那一段薪酬标准，有的也用仓储函数先写进去。已封账的月份在测试里直接把状态
//! 改成"已封账"（封账本身是 WP17 的用例，这里只要它的效果）。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，期望值写成 `yuan("…")`
//! 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。每个测试用自己的临时目录
//! （系统临时目录下带进程号的本项目专属目录），测完清理。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::standards::{FIELD_AMOUNT, FIELD_EFFECTIVE_TO, FIELD_EMPLOYEE, TRACEBACK_HINT};
use hr_app::pay::view::SalaryStandardRow;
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
    EntryOrigin, PayItemId, PayMember, PayMethod, PayMonth, PayPeriod, PayRule, PayRuleId,
    PeriodStatus, SalaryStandard, SalaryStandardId, StandardSource,
};
use hr_domain::pay_rule;
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 「不计发原因」字典里"借调"的编码（预置的五条之一；领域层还没有给它们定常量，测试里先写在这里）。
const OFF_SECONDMENT: &str = "secondment";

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

/// 和这个人别的段重叠时领域层报的那句话（字段是 `standard`，不针对表单上的某一栏）。
fn overlap_of(error: AppError) -> String {
    match error {
        AppError::Domain(error) => {
            assert_eq!(error.field, Some("standard"), "重叠是整段的问题");
            assert!(
                error.message.contains("重叠"),
                "文字来自领域层：{}",
                error.message
            );
            error.message
        }
        other => panic!("重叠应当是领域层的那句原话，实际是 {other:?}"),
    }
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_standards_{tag}_{}",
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
    /// 用服务打开（第一次打开会预置字典、工资项目），操作人是 [`BY`]。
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

    /// 登记一个人：最初入职日期和进入本公司时间都是 2015-07-01，在岗，在 `department`（可以没有部门）。
    /// 身份证号用不存在的地址码，全部编造。
    fn employee_in(
        &self,
        employee_no: &str,
        name: &str,
        department: Option<DepartmentId>,
    ) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: Some(day("2015-07-01")),
                first_entry_date: Some(day("2015-07-01")),
                employment_status: codes::status::ON_DUTY.to_string(),
                department_id: department,
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 作废一名员工的档案（记录还在库里）。
    fn void_employee(&self, employee: EmployeeId) {
        self.raw(|conn| repo::employee::void_employee(conn, employee, AT, BY).expect("作废员工"));
    }

    /// 直接往库里写一段薪酬标准（不走服务层，用来摆好"修改 / 作废"之前的样子）；`to` 是截止月份，`None` 是一直有效。
    fn standard_in(
        &self,
        employee: EmployeeId,
        method: PayMethod,
        from: &str,
        to: Option<&str>,
        amount: &str,
    ) -> SalaryStandardId {
        let mut standard = self.draft(employee, method, from, to, amount);
        self.raw(|conn| {
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
        });
        standard.id
    }

    /// 一段还没保存的薪酬标准（编号是 0）：`to` 是截止月份，`None` 是一直有效；金额以元为单位给。
    fn draft(
        &self,
        employee: EmployeeId,
        method: PayMethod,
        from: &str,
        to: Option<&str>,
        amount: &str,
    ) -> SalaryStandard {
        SalaryStandard {
            id: SalaryStandardId(0),
            employee_id: employee,
            method,
            effective_from: ym(from),
            effective_to: to.map(ym),
            amount_cents: yuan(amount),
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        }
    }

    /// 库里的某一段（作废的也取得到）。
    fn stored(&self, id: SalaryStandardId) -> Option<SalaryStandard> {
        self.raw(|conn| repo::pay::salary_standard(conn, id).expect("取薪酬标准"))
    }

    /// 某人库里的全部各段（含作废的），按生效月份、编号排列。
    fn segments(&self, employee: EmployeeId) -> Vec<SalaryStandard> {
        self.raw(|conn| {
            let mut segments =
                repo::pay::salary_standards(conn, Some(employee), true).expect("读薪酬标准");
            segments.sort_by(|left, right| {
                (left.effective_from, left.id).cmp(&(right.effective_from, right.id))
            });
            segments
        })
    }

    /// 某人各段的"起、止、金额、是否作废"（按生效月份排列），用来比较"库里的段有没有被动过"。
    fn shape_of(&self, employee: EmployeeId) -> Vec<(YearMonth, Option<YearMonth>, i64, bool)> {
        self.segments(employee)
            .into_iter()
            .map(|segment| {
                (
                    segment.effective_from,
                    segment.effective_to,
                    segment.amount_cents,
                    segment.voided,
                )
            })
            .collect()
    }

    /// 把计算要用的参数按参考值各登一版（没有参考值的不登）。
    fn seed_rules(&self, effective: &str) {
        self.raw(|conn| {
            for spec in pay_rule::RULES {
                if let Some(value) = pay_rule::default_value(spec.key)
                    && !value.is_empty()
                {
                    let mut rule = PayRule {
                        id: PayRuleId(0),
                        rule_key: spec.key.to_string(),
                        effective_from: ym(effective),
                        value_text: value.to_string(),
                        note: String::new(),
                        voided: false,
                    };
                    repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
                }
            }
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

    /// 某个月这个人的名单行（含已移出的）；没有返回 `None`。
    fn member_row(&self, month: &str, employee: EmployeeId) -> Option<PayMember> {
        self.raw(|conn| {
            let period = repo::pay::pay_period_by_month(conn, pay(month))
                .expect("取月份")
                .expect("月份已经建了");
            repo::pay::pay_member_of(conn, period.id, employee).expect("读名单行")
        })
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

    /// 某人在某个月生效的那一段的编号（没有是 `None`）。
    fn current_id(&self, employee: EmployeeId, month: &str) -> Option<SalaryStandardId> {
        self.service
            .current_salary_standard(employee, pay(month))
            .expect("取现行的一段")
            .map(|segment| segment.id)
    }

    /// 走服务层保存一段薪酬标准，返回追溯提示。
    fn save(&self, standard: &mut SalaryStandard) -> Vec<String> {
        self.service
            .save_salary_standard(standard)
            .expect("保存薪酬标准")
    }
}

// ---------- 新旧两段的衔接 ----------

/// 新的一段接在后面：原来一直有效的一段自动截止到新的一段生效月份的上一个月；编号回填；哪个月是哪一段按月份取；
/// 日志写明"原来的一段截止到 ×× 月"，不带金额。
#[test]
fn a_new_segment_cuts_the_previous_one_at_the_month_before() {
    let f = Fixture::new("link");
    let jia = f.employee_in("T0001", "测试甲", None);
    let old_id = f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00");
    assert_eq!(f.stored(old_id).expect("旧的一段在").effective_to, None);

    let mut new = f.draft(jia, PayMethod::Monthly, "2027-05", None, "6,000.00");
    let before = clock::now_text();
    assert_eq!(
        f.save(&mut new),
        Vec::<String>::new(),
        "没有已封账的月份，没有追溯提示"
    );
    let after = clock::now_text();
    assert_ne!(new.id.0, 0, "保存后编号回填");
    assert_eq!(
        (new.effective_to, new.source),
        (None, StandardSource::Manual)
    );

    let old = f.stored(old_id).expect("旧的一段还在");
    assert_eq!(
        old.effective_to,
        Some(ym("2027-04")),
        "旧的一段截止到新的一段生效月份的上一个月"
    );
    assert_eq!(
        (old.method, old.amount_cents),
        (PayMethod::Annual, yuan("150,000.00")),
        "旧的一段的发法和金额不动"
    );
    let saved = f.stored(new.id).expect("新的一段在库里");
    assert_eq!(
        (
            saved.employee_id,
            saved.method,
            saved.effective_from,
            saved.effective_to,
            saved.amount_cents,
        ),
        (
            jia,
            PayMethod::Monthly,
            ym("2027-05"),
            None,
            yuan("6,000.00")
        )
    );

    // 哪个月是哪一段：生效之前没有，4 月还是旧的一段，5 月起是新的一段
    assert_eq!(f.current_id(jia, "2025-12"), None);
    assert_eq!(f.current_id(jia, "2026-01"), Some(old_id));
    assert_eq!(f.current_id(jia, "2027-04"), Some(old_id));
    assert_eq!(f.current_id(jia, "2027-05"), Some(new.id));
    assert_eq!(f.current_id(jia, "2027-12"), Some(new.id));

    let log = f.audit(codes::audit::REGISTER, codes::entity::SALARY_STANDARD);
    assert_eq!(log.len(), 1, "登记记一条日志");
    assert_eq!(log[0].entity_id, new.id.0.to_string(), "对象编号是记录编号");
    assert_eq!(log[0].actor, BY);
    assert!(
        before <= log[0].acted_at && log[0].acted_at <= after,
        "日志时间是保存那一刻：{before} / {} / {after}",
        log[0].acted_at
    );
    assert!(log[0].changed_fields.is_empty());
    assert_eq!(
        log[0].summary,
        "登记 测试甲（T0001）的薪酬标准：自 2027-05 起按固定月金额，原来的一段截止到 2027-04"
    );

    // 原来的一段有截止月份（不早于新的生效月份）：照样衔接
    let yi = f.employee_in("T0002", "测试乙", None);
    let yi_old = f.standard_in(
        yi,
        PayMethod::Annual,
        "2026-01",
        Some("2027-12"),
        "120,000.00",
    );
    let mut yi_new = f.draft(yi, PayMethod::Annual, "2027-07", None, "130,000.00");
    f.save(&mut yi_new);
    assert_eq!(
        f.stored(yi_old).expect("在").effective_to,
        Some(ym("2027-06"))
    );

    // 原来的一段的截止早于新的生效月份（中间本来就空着）：不动它，日志里也不写"原来的一段"
    let bing = f.employee_in("T0003", "测试丙", None);
    let bing_old = f.standard_in(
        bing,
        PayMethod::Annual,
        "2026-01",
        Some("2026-06"),
        "100,000.00",
    );
    let mut bing_new = f.draft(bing, PayMethod::Annual, "2027-01", None, "110,000.00");
    f.save(&mut bing_new);
    assert_eq!(
        f.stored(bing_old).expect("在").effective_to,
        Some(ym("2026-06"))
    );
    let log = f.audit(codes::audit::REGISTER, codes::entity::SALARY_STANDARD);
    assert_eq!(
        log[0].summary,
        "登记 测试丙（T0003）的薪酬标准：自 2027-01 起按年薪制"
    );
}

/// 在中间插一段：两头填对时通过、前后两段都不动；重叠时报领域层的那句原话，什么都不写。修改时同样只查不重叠。
#[test]
fn a_segment_in_the_middle_needs_both_dates_to_fit() {
    let f = Fixture::new("middle");
    let jia = f.employee_in("T0001", "测试甲", None);
    let first = f.standard_in(
        jia,
        PayMethod::Annual,
        "2026-01",
        Some("2026-12"),
        "150,000.00",
    );
    let last = f.standard_in(jia, PayMethod::Annual, "2027-03", None, "160,000.00");
    let untouched = f.shape_of(jia);

    // 伸进后面一段：有截止月份的、一直有效的各一种
    let mut long = f.draft(
        jia,
        PayMethod::Monthly,
        "2027-01",
        Some("2027-06"),
        "5,000.00",
    );
    let message = overlap_of(
        f.service
            .save_salary_standard(&mut long)
            .expect_err("重叠被拒"),
    );
    assert!(
        message.contains("自 2027-01 起和自 2027-03 起的两段薪酬标准时间上重叠"),
        "{message}"
    );
    assert_eq!(long.id.0, 0, "被拒时传进来的那一段不变");
    let mut open_ended = f.draft(jia, PayMethod::Monthly, "2027-01", None, "5,000.00");
    overlap_of(
        f.service
            .save_salary_standard(&mut open_ended)
            .expect_err("重叠被拒"),
    );

    // 伸进前面一段
    let mut early = f.draft(
        jia,
        PayMethod::Monthly,
        "2026-07",
        Some("2026-12"),
        "5,000.00",
    );
    let message = overlap_of(
        f.service
            .save_salary_standard(&mut early)
            .expect_err("重叠被拒"),
    );
    assert!(
        message.contains("自 2026-01 起和自 2026-07 起的两段薪酬标准时间上重叠"),
        "{message}"
    );

    // 和已有的一段同一个月起
    let mut same_start = f.draft(jia, PayMethod::Monthly, "2027-03", None, "5,000.00");
    let message = overlap_of(
        f.service
            .save_salary_standard(&mut same_start)
            .expect_err("重叠被拒"),
    );
    assert!(
        message.contains("有两段薪酬标准都自 2027-03 起生效"),
        "{message}"
    );

    assert_eq!(f.shape_of(jia), untouched, "被拒时库里的段一个都不动");
    assert_eq!(
        f.audit(codes::audit::REGISTER, codes::entity::SALARY_STANDARD)
            .len(),
        0
    );

    // 两头填对（正好补上空着的两个月）：通过，前后两段都不动
    let mut gap = f.draft(
        jia,
        PayMethod::Monthly,
        "2027-01",
        Some("2027-02"),
        "5,000.00",
    );
    assert_eq!(f.save(&mut gap), Vec::<String>::new());
    let mut expected = untouched.clone();
    expected.insert(
        1,
        (ym("2027-01"), Some(ym("2027-02")), yuan("5,000.00"), false),
    );
    assert_eq!(f.shape_of(jia), expected);
    assert_eq!(f.current_id(jia, "2027-02"), Some(gap.id));
    assert_eq!(f.current_id(jia, "2027-03"), Some(last));
    assert_eq!(f.current_id(jia, "2026-12"), Some(first));

    // 修改：截止月份伸进后面一段 → 拒；缩成一个月 → 通过
    let mut edit = f.stored(gap.id).expect("在");
    edit.effective_to = Some(ym("2027-04"));
    let message = overlap_of(
        f.service
            .save_salary_standard(&mut edit)
            .expect_err("重叠被拒"),
    );
    assert!(
        message.contains("自 2027-01 起和自 2027-03 起的两段薪酬标准时间上重叠"),
        "{message}"
    );
    assert_eq!(f.shape_of(jia), expected, "被拒时库里的段一个都不动");
    edit.effective_to = Some(ym("2027-01"));
    f.save(&mut edit);
    assert_eq!(
        f.stored(gap.id).expect("在").effective_to,
        Some(ym("2027-01"))
    );
    let log = f.audit(codes::audit::MODIFY, codes::entity::SALARY_STANDARD);
    assert_eq!(
        log[0].summary,
        "修改 测试甲（T0001）的薪酬标准：自 2027-01 起至 2027-01 按固定月金额"
    );
}

/// 修改最晚的那一段：生效月份提前或推后，前面那一段的截止跟着走；只改金额、截止时前面那一段不动。
#[test]
fn modifying_the_latest_segment_takes_the_cut_of_the_previous_one_with_it() {
    let f = Fixture::new("move");
    let jia = f.employee_in("T0001", "测试甲", None);
    let first = f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00");
    let mut latest = f.draft(jia, PayMethod::Monthly, "2027-05", None, "6,000.00");
    f.save(&mut latest);
    assert_eq!(
        f.stored(first).expect("在").effective_to,
        Some(ym("2027-04"))
    );

    // 提前到 3 月：前面那一段跟着截止到 2 月
    latest.effective_from = ym("2027-03");
    assert_eq!(f.save(&mut latest), Vec::<String>::new());
    assert_eq!(
        f.stored(first).expect("在").effective_to,
        Some(ym("2027-02"))
    );
    assert_eq!(
        f.stored(latest.id).expect("在").effective_from,
        ym("2027-03")
    );
    let log = f.audit(codes::audit::MODIFY, codes::entity::SALARY_STANDARD);
    assert_eq!(
        log[0].summary,
        "修改 测试甲（T0001）的薪酬标准：自 2027-03 起按固定月金额，原来的一段截止到 2027-02"
    );

    // 只改金额、加截止月份：前面那一段不动，日志里不写"原来的一段"
    latest.amount_cents = yuan("6,500.00");
    latest.effective_to = Some(ym("2027-08"));
    f.save(&mut latest);
    assert_eq!(
        f.stored(first).expect("在").effective_to,
        Some(ym("2027-02"))
    );
    let log = f.audit(codes::audit::MODIFY, codes::entity::SALARY_STANDARD);
    assert_eq!(
        log[0].summary,
        "修改 测试甲（T0001）的薪酬标准：自 2027-03 起至 2027-08 按固定月金额"
    );

    // 推迟到 9 月：和前面那一段不再重叠，前面那一段保持截止在 2 月（3～8 月没有标准，是事实，不替使用者补）
    latest.effective_from = ym("2027-09");
    latest.effective_to = None;
    f.save(&mut latest);
    assert_eq!(
        f.stored(first).expect("在").effective_to,
        Some(ym("2027-02"))
    );
    assert_eq!(f.current_id(jia, "2027-02"), Some(first));
    assert_eq!(f.current_id(jia, "2027-05"), None);
    assert_eq!(f.current_id(jia, "2027-09"), Some(latest.id));

    // 改到前面那一段开始之前去（不是"接在后面"，系统不替使用者衔接）：重叠，拒
    let mut edit = f.stored(latest.id).expect("在");
    edit.effective_from = ym("2025-06");
    let message = overlap_of(
        f.service
            .save_salary_standard(&mut edit)
            .expect_err("重叠被拒"),
    );
    assert!(
        message.contains("自 2025-06 起和自 2026-01 起的两段薪酬标准时间上重叠"),
        "{message}"
    );
    assert_eq!(
        f.stored(latest.id).expect("在").effective_from,
        ym("2027-09")
    );
    assert_eq!(
        f.stored(first).expect("在").effective_to,
        Some(ym("2027-02"))
    );
}

// ---------- 金额和月份 ----------

/// 金额为负、截止月份早于生效月份各报错（文字来自领域层，落在表单对应的字段上），什么都不写；0 和"同一个月"合法；
/// 修改时同样拦。
#[test]
fn negative_amounts_and_reversed_dates_are_refused() {
    let f = Fixture::new("values");
    let jia = f.employee_in("T0001", "测试甲", None);

    let mut negative = f.draft(jia, PayMethod::Annual, "2027-01", None, "-1.00");
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut negative)
            .expect_err("负数被拒"),
    );
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, Some(FIELD_AMOUNT), "{issues:?}");
    assert!(
        issues[0]
            .message
            .contains("自 2027-01 起的那一段薪酬标准不能是负数"),
        "{}",
        issues[0].message
    );
    assert_eq!(negative.id.0, 0, "被拒时传进来的那一段不变");

    let mut reversed = f.draft(
        jia,
        PayMethod::Monthly,
        "2027-05",
        Some("2027-04"),
        "5,000.00",
    );
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut reversed)
            .expect_err("截止早于生效被拒"),
    );
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, Some(FIELD_EFFECTIVE_TO), "{issues:?}");
    assert!(
        issues[0]
            .message
            .contains("截止月份（2027-04）早于生效月份"),
        "{}",
        issues[0].message
    );

    assert!(f.segments(jia).is_empty(), "被拒时什么都不写");
    assert_eq!(
        f.audit(codes::audit::REGISTER, codes::entity::SALARY_STANDARD)
            .len(),
        0
    );

    // 0 和"截止月份等于生效月份"都合法
    let mut zero = f.draft(jia, PayMethod::Monthly, "2027-01", Some("2027-01"), "0.00");
    f.save(&mut zero);
    let stored = f.stored(zero.id).expect("在");
    assert_eq!(
        (stored.amount_cents, stored.effective_to),
        (0, Some(ym("2027-01")))
    );

    // 修改时同样拦
    let mut edit = stored.clone();
    edit.amount_cents = -500;
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut edit)
            .expect_err("负数被拒"),
    );
    assert_eq!(issues[0].field, Some(FIELD_AMOUNT));
    let mut edit = stored.clone();
    edit.effective_from = ym("2027-03");
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut edit)
            .expect_err("截止早于生效被拒"),
    );
    assert_eq!(issues[0].field, Some(FIELD_EFFECTIVE_TO));
    assert_eq!(f.stored(zero.id), Some(stored), "被拒时库里的那一段不变");
    assert_eq!(
        f.audit(codes::audit::MODIFY, codes::entity::SALARY_STANDARD)
            .len(),
        0
    );
}

// ---------- 作废 ----------

/// 作废现行的一段：前一段恢复成一直有效，作废的段留在库里；原因必填、作废过的不能再作废；作废的不是最晚的一段时
/// 不碰别的段。
#[test]
fn voiding_the_latest_segment_reopens_the_previous_one() {
    let f = Fixture::new("void");
    let jia = f.employee_in("T0001", "测试甲", None);
    let first = f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00");
    let mut second = f.draft(jia, PayMethod::Monthly, "2027-05", None, "6,000.00");
    f.save(&mut second);
    assert_eq!(
        f.stored(first).expect("在").effective_to,
        Some(ym("2027-04"))
    );

    // 作废现行的一段：前一段恢复成一直有效（原因两头的空白去掉后记进日志）
    let before = clock::now_text();
    f.service
        .void_salary_standard(second.id, "  登记错了（编造）  ")
        .expect("作废");
    let after = clock::now_text();
    let first_now = f.stored(first).expect("前一段还在");
    assert_eq!(first_now.effective_to, None, "前一段恢复成一直有效");
    let second_now = f.stored(second.id).expect("作废的段还在库里，不删除");
    assert!(second_now.voided);
    assert_eq!(second_now.effective_from, ym("2027-05"));
    assert_eq!(f.current_id(jia, "2027-06"), Some(first));
    let log = f.audit(codes::audit::VOID, codes::entity::SALARY_STANDARD);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].entity_id, second.id.0.to_string());
    assert_eq!(log[0].actor, BY);
    assert!(
        before <= log[0].acted_at && log[0].acted_at <= after,
        "日志时间是作废那一刻：{before} / {} / {after}",
        log[0].acted_at
    );
    assert_eq!(
        log[0].summary,
        "作废 测试甲（T0001）自 2027-05 起的那一段薪酬标准；原因：登记错了（编造）；前面一段恢复成一直有效"
    );

    // 再作废一次、原因空着、编号不存在：都拒，不动库里的段，不记日志
    assert_eq!(
        message_of(
            f.service
                .void_salary_standard(second.id, "再来一次")
                .expect_err("已作废")
        ),
        "这段薪酬标准已经作废"
    );
    assert_eq!(
        message_of(
            f.service
                .void_salary_standard(first, "   ")
                .expect_err("要原因")
        ),
        "作废薪酬标准要填写原因，原因会记进操作日志"
    );
    assert_eq!(
        message_of(
            f.service
                .void_salary_standard(SalaryStandardId(9_999), "不存在")
                .expect_err("编号不存在")
        ),
        "要作废的这段薪酬标准在数据文件里找不到了，请关掉对话框重新打开"
    );
    assert_eq!(f.stored(first), Some(first_now));
    assert_eq!(
        f.audit(codes::audit::VOID, codes::entity::SALARY_STANDARD)
            .len(),
        1
    );

    // 作废的不是最晚的一段：前后的段都不动，空出来的月份没有标准
    let bing = f.employee_in("T0003", "测试丙", None);
    let b1 = f.standard_in(
        bing,
        PayMethod::Annual,
        "2026-01",
        Some("2026-06"),
        "100,000.00",
    );
    let b2 = f.standard_in(
        bing,
        PayMethod::Monthly,
        "2026-07",
        Some("2027-04"),
        "3,000.00",
    );
    let mut b3 = f.draft(bing, PayMethod::Monthly, "2027-05", None, "3,200.00");
    f.save(&mut b3);
    f.service
        .void_salary_standard(b2, "这一段登记错了（编造）")
        .expect("作废中间的一段");
    assert_eq!(f.stored(b1).expect("在").effective_to, Some(ym("2026-06")));
    assert_eq!(f.stored(b3.id).expect("在").effective_to, None);
    assert!(f.stored(b2).expect("在").voided);
    assert_eq!(f.current_id(bing, "2026-07"), None);
    let log = f.audit(codes::audit::VOID, codes::entity::SALARY_STANDARD);
    assert_eq!(
        log[0].summary,
        "作废 测试丙（T0003）自 2026-07 起的那一段薪酬标准；原因：这一段登记错了（编造）"
    );

    // 前一段的截止是自己填的、正好在最晚一段的上一个月：库里分不出来，一律恢复成一直有效
    let yi = f.employee_in("T0002", "测试乙", None);
    let y1 = f.standard_in(
        yi,
        PayMethod::Annual,
        "2026-01",
        Some("2027-04"),
        "120,000.00",
    );
    let y2 = f.standard_in(yi, PayMethod::Monthly, "2027-05", None, "4,000.00");
    f.service
        .void_salary_standard(y2, "登记错了（编造）")
        .expect("作废");
    assert_eq!(f.stored(y1).expect("在").effective_to, None);

    // 前一段的截止早于最晚一段的上一个月（中间本来就空着）：不动
    let ding = f.employee_in("T0004", "测试丁", None);
    let d1 = f.standard_in(
        ding,
        PayMethod::Annual,
        "2026-01",
        Some("2026-06"),
        "100,000.00",
    );
    let mut d2 = f.draft(ding, PayMethod::Monthly, "2027-05", None, "3,000.00");
    f.save(&mut d2);
    f.service
        .void_salary_standard(d2.id, "登记错了（编造）")
        .expect("作废");
    assert_eq!(f.stored(d1).expect("在").effective_to, Some(ym("2026-06")));
}

// ---------- 落在已封账月份 ----------

/// 日期段落在已封账的工资月份（那个月这个人是计发的）：保存照常，返回二期方案 5.6 的那句原话，不拦；
/// 已封账月份存的金额、月份记录都不变；编辑中的月份按新的数据算。
///
/// 已封账的月份在测试里直接改状态，没有写快照（封账的用例在 WP17）。编辑中的月份如果和它在同一个纳税年度、又排在它之后，
/// 装配个税累计时要读它的快照、算不出来；所以让编辑中的月份落在下一年的头一期（税款所属期 2027-01），累计从头起算、不依赖它。
#[test]
fn a_segment_reaching_into_closed_months_returns_the_hint_and_changes_nothing_stored() {
    let f = Fixture::new("closed");
    f.seed_rules("2026-01");
    let jia = f.employee_in("T0001", "测试甲", None);
    let yi = f.employee_in("T0002", "测试乙", None);
    let jia_old = f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00");
    let yi_old = f.standard_in(yi, PayMethod::Annual, "2026-01", None, "120,000.00");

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
    f.service
        .calculate_payroll(pay(closed_month))
        .expect("计算 2026-11");
    f.close(closed_month, "2026-12-10 18:00:00");
    f.create(open_month, "2027-01-10");
    f.service
        .calculate_payroll(pay(open_month))
        .expect("计算 2026-12");
    let open_view = f.service.payroll(pay(open_month)).expect("取页面数据");
    assert!(open_view.problems.is_empty(), "{:?}", open_view.problems);
    assert!(!open_view.needs_recalc, "改之前编辑中月份的结果是最新的");

    let jia_cells = f.cells(closed_month, jia);
    let yi_cells = f.cells(closed_month, yi);
    assert_eq!(
        f.amount_of(closed_month, jia, pay_item::ANNUAL_SALARY),
        Some(yuan("150,000.00")),
        "已封账月份存的年度薪酬是旧标准的数：{jia_cells:?}"
    );
    let closed_period = || {
        f.raw(|conn| {
            repo::pay::pay_period_by_month(conn, pay(closed_month))
                .expect("取月份")
                .expect("月份已经建了")
        })
    };
    let closed_before = closed_period();
    assert_eq!(closed_before.status, PeriodStatus::Closed);

    // 追溯登记：自 2026-06 起，覆盖已封账的 2026-11
    assert_eq!(TRACEBACK_HINT, "已封账月份的工资不变。");
    let mut retro = f.draft(jia, PayMethod::Annual, "2026-06", None, "180,000.00");
    assert_eq!(
        f.save(&mut retro),
        vec![TRACEBACK_HINT.to_string()],
        "落在已封账月份：照常保存，返回那句提示"
    );
    assert_eq!(
        f.stored(jia_old).expect("在").effective_to,
        Some(ym("2026-05")),
        "照常衔接"
    );
    assert_eq!(
        f.cells(closed_month, jia),
        jia_cells,
        "已封账月份存的金额不变"
    );
    assert_eq!(closed_period(), closed_before, "已封账月份的记录不变");
    assert!(
        !f.service
            .payroll(pay(closed_month))
            .expect("取已封账月份的页面数据")
            .needs_recalc,
        "已封账月份不重算"
    );

    // 编辑中的月份按新的数据算：结果不是最新的了，重算后是新标准的数
    assert!(
        f.service
            .payroll(pay(open_month))
            .expect("取页面数据")
            .needs_recalc,
        "改了薪酬标准之后编辑中的月份要重算"
    );
    assert_eq!(
        f.amount_of(open_month, jia, pay_item::ANNUAL_SALARY),
        Some(yuan("150,000.00")),
        "重算之前存的还是旧的数"
    );
    f.service
        .calculate_payroll(pay(open_month))
        .expect("重算 2026-12");
    assert_eq!(
        f.amount_of(open_month, jia, pay_item::ANNUAL_SALARY),
        Some(yuan("180,000.00"))
    );
    assert_eq!(
        f.cells(closed_month, jia),
        jia_cells,
        "已封账月份存的金额仍不变"
    );

    // 那个月不计发的人（乙）：他的追溯不提示
    assert_eq!(
        yi_cells
            .iter()
            .find(|(code, _, _)| code == pay_item::ANNUAL_SALARY)
            .map(|(_, cents, _)| *cents),
        Some(None),
        "不计发的人已封账月份的年度薪酬是空的"
    );
    let mut yi_retro = f.draft(yi, PayMethod::Annual, "2026-06", None, "130,000.00");
    assert_eq!(
        f.save(&mut yi_retro),
        Vec::<String>::new(),
        "不计发的月份不算"
    );
    assert_eq!(
        f.stored(yi_old).expect("在").effective_to,
        Some(ym("2026-05"))
    );

    // 新的一段从已封账月份之后起、截止在它之前：都不提示
    let bing = f.employee_in("T0003", "测试丙", None);
    let mut later = f.draft(bing, PayMethod::Annual, open_month, None, "100,000.00");
    assert_eq!(
        f.save(&mut later),
        Vec::<String>::new(),
        "从已封账月份之后起"
    );
    let mut early = f.draft(
        bing,
        PayMethod::Monthly,
        "2026-01",
        Some("2026-10"),
        "3,000.00",
    );
    assert_eq!(
        f.save(&mut early),
        Vec::<String>::new(),
        "截止在已封账月份之前"
    );

    // 修改一段、让它的日期段伸进已封账月份：同样提示
    let mut edit = f.stored(retro.id).expect("在");
    edit.effective_to = Some(ym(closed_month));
    assert_eq!(
        f.save(&mut edit),
        vec![TRACEBACK_HINT.to_string()],
        "截止在已封账月份上也算落在里面"
    );

    // 已作废的月份不算
    f.create("2027-01", "2027-02-10");
    f.service
        .void_period(pay("2027-01"), "建重复了（编造）")
        .expect("作废 2027-01");
    let mut after_gap = f.draft(jia, PayMethod::Annual, "2027-01", None, "190,000.00");
    assert_eq!(
        f.save(&mut after_gap),
        Vec::<String>::new(),
        "已作废的月份不算"
    );
}

// ---------- 日志 ----------

/// 登记、修改、作废的日志摘要里都不出现金额（元的写法、纯数字、分成数字都不出现），写明是谁、自几月起。
#[test]
fn summaries_in_the_log_never_contain_amounts() {
    let f = Fixture::new("log");
    let jia = f.employee_in("T0001", "测试甲", None);
    let old = f.standard_in(jia, PayMethod::Annual, "2026-01", None, "123,456.79");
    let mut new = f.draft(
        jia,
        PayMethod::Monthly,
        "2027-05",
        Some("2027-08"),
        "9,876.54",
    );
    f.save(&mut new);
    new.amount_cents = yuan("9,876.55");
    new.note = "测试备注（编造）".to_string();
    f.save(&mut new);
    f.service
        .void_salary_standard(new.id, "登记错了（编造）")
        .expect("作废");

    let entries: Vec<AuditEntry> = f
        .raw(|conn| repo::system::audit_log(conn, None, 1000).expect("读操作日志"))
        .into_iter()
        .filter(|entry| entry.entity_type == codes::entity::SALARY_STANDARD)
        .collect();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.action.as_str())
            .collect::<Vec<_>>(),
        [
            codes::audit::VOID,
            codes::audit::MODIFY,
            codes::audit::REGISTER
        ],
        "新的在前"
    );
    assert_eq!(
        entries[2].summary,
        "登记 测试甲（T0001）的薪酬标准：自 2027-05 起至 2027-08 按固定月金额，原来的一段截止到 2027-04"
    );
    assert_eq!(
        entries[1].summary,
        "修改 测试甲（T0001）的薪酬标准：自 2027-05 起至 2027-08 按固定月金额"
    );
    assert_eq!(
        entries[0].summary,
        "作废 测试甲（T0001）自 2027-05 起的那一段薪酬标准；原因：登记错了（编造）；前面一段恢复成一直有效"
    );
    for entry in &entries {
        // 新旧两段的金额：带千分位的、纯数字的、"分"的数，连同改了 1 分之后的那个数
        for text in [
            "123,456", "123456", "12345679", "9,876", "9876", "987654", "987655", "9,877",
        ] {
            assert!(
                !entry.summary.contains(text),
                "日志里不写金额：{} 里有 {text}",
                entry.summary
            );
        }
        assert!(entry.changed_fields.is_empty());
        assert!(
            entry.entity_id.parse::<i64>().is_ok(),
            "对象编号是记录编号：{}",
            entry.entity_id
        );
    }
    assert_eq!(
        f.stored(old).expect("在").amount_cents,
        yuan("123,456.79"),
        "旧的一段的金额原样在库里（只是不进日志）"
    );
}

// ---------- 列表 ----------

/// 列表的每一行带工号、姓名、部门名称（部门取档案上现在的）；含作废的段和档案已作废的人；按员工、生效月份排列；
/// 只列一个人的也可以。
#[test]
fn salary_standards_rows_carry_employee_number_name_and_department() {
    let f = Fixture::new("rows");
    let departments = f.departments(&[("A", "测试甲部", 1), ("B", "测试乙部", 2)]);
    let (dept_a, dept_b) = (departments[0], departments[1]);
    let jia = f.employee_in("T0001", "测试甲", Some(dept_a));
    let yi = f.employee_in("T0002", "测试乙", Some(dept_b));
    let bing = f.employee_in("T0003", "测试丙", None);
    let jia_2026 = f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00");
    let mut jia_2027 = f.draft(jia, PayMethod::Monthly, "2027-05", None, "6,000.00");
    f.save(&mut jia_2027);
    let yi_old = f.standard_in(
        yi,
        PayMethod::Monthly,
        "2025-01",
        Some("2025-12"),
        "2,800.00",
    );
    let yi_2026 = f.standard_in(yi, PayMethod::Annual, "2026-01", None, "120,000.00");
    let bing_2026 = f.standard_in(bing, PayMethod::Monthly, "2026-01", None, "3,000.00");
    f.service
        .void_salary_standard(yi_old, "登记错了（编造）")
        .expect("作废");

    let rows: Vec<SalaryStandardRow> = f.service.salary_standards(None).expect("取列表");
    let keys: Vec<(String, YearMonth)> = rows
        .iter()
        .map(|row| (row.employee_no.clone(), row.standard.effective_from))
        .collect();
    assert_eq!(
        keys,
        [
            ("T0001".to_string(), ym("2026-01")),
            ("T0001".to_string(), ym("2027-05")),
            ("T0002".to_string(), ym("2025-01")),
            ("T0002".to_string(), ym("2026-01")),
            ("T0003".to_string(), ym("2026-01")),
        ],
        "按员工、生效月份排列，作废的段也在"
    );
    let row = |employee_no: &str, from: &str| {
        rows.iter()
            .find(|row| row.employee_no == employee_no && row.standard.effective_from == ym(from))
            .unwrap_or_else(|| panic!("{employee_no} 自 {from} 起的那一段不在列表里"))
    };
    assert_eq!(
        (
            row("T0001", "2026-01").name.clone(),
            row("T0001", "2026-01").department.clone()
        ),
        ("测试甲".to_string(), "测试甲部".to_string())
    );
    assert_eq!(row("T0002", "2026-01").department, "测试乙部");
    assert_eq!(
        row("T0003", "2026-01").department,
        "",
        "没有部门的人部门名称是空的"
    );
    let voided = row("T0002", "2025-01");
    assert!(voided.standard.voided, "作废的段也列出来");
    assert_eq!(voided.standard.id, yi_old);
    // 段本身原样（库里读到的是什么就是什么）
    assert_eq!(
        row("T0001", "2026-01").standard,
        f.stored(jia_2026).expect("在")
    );
    assert_eq!(
        row("T0001", "2026-01").standard.effective_to,
        Some(ym("2027-04"))
    );
    assert_eq!(row("T0002", "2026-01").standard.id, yi_2026);
    assert_eq!(row("T0003", "2026-01").standard.id, bing_2026);

    // 只列一个人的
    let mine = f.service.salary_standards(Some(jia)).expect("取一个人的");
    assert_eq!(mine.len(), 2);
    assert!(mine.iter().all(|row| {
        row.standard.employee_id == jia && row.employee_no == "T0001" && row.name == "测试甲"
    }));
    assert_eq!(
        f.service
            .salary_standards(Some(EmployeeId(9_999)))
            .expect("没有段的人")
            .len(),
        0
    );

    // 档案已作废的人也在清单里（他的历史几段还要能看）
    f.void_employee(jia);
    let rows = f.service.salary_standards(None).expect("取列表");
    let jia_rows: Vec<&SalaryStandardRow> = rows
        .iter()
        .filter(|row| row.employee_no == "T0001")
        .collect();
    assert_eq!(jia_rows.len(), 2);
    assert_eq!(jia_rows[0].department, "测试甲部");
}

// ---------- 保存之前的几道检查 ----------

/// 员工不存在或已作废：按人员一栏报回；修改时这一段要在库里、没作废、还是同一个人的；被拒时什么都不写、不记日志。
#[test]
fn saving_refuses_a_missing_or_voided_employee_and_a_record_that_cannot_be_edited() {
    let f = Fixture::new("guards");
    let jia = f.employee_in("T0001", "测试甲", None);
    let bing = f.employee_in("T0003", "测试丙", None);

    // 员工不存在 / 档案已作废
    let mut orphan = f.draft(
        EmployeeId(9_999),
        PayMethod::Annual,
        "2027-01",
        None,
        "1.00",
    );
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut orphan)
            .expect_err("员工不存在"),
    );
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, Some(FIELD_EMPLOYEE), "{issues:?}");
    let yi = f.employee_in("T0002", "测试乙", None);
    f.void_employee(yi);
    let mut for_voided = f.draft(yi, PayMethod::Annual, "2027-01", None, "1.00");
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut for_voided)
            .expect_err("员工已作废"),
    );
    assert_eq!(issues[0].field, Some(FIELD_EMPLOYEE), "{issues:?}");

    // 修改：编号不存在 / 换成另一个人 / 这一段已经作废
    let mut ghost = f.draft(jia, PayMethod::Annual, "2027-01", None, "1.00");
    ghost.id = SalaryStandardId(9_999);
    assert_eq!(
        message_of(
            f.service
                .save_salary_standard(&mut ghost)
                .expect_err("编号不存在")
        ),
        "要修改的这段薪酬标准在数据文件里找不到了，请关掉对话框重新打开"
    );
    let old = f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00");
    let mut moved = f.stored(old).expect("在");
    moved.employee_id = bing;
    assert_eq!(
        message_of(
            f.service
                .save_salary_standard(&mut moved)
                .expect_err("换人")
        ),
        "修改时不能把薪酬标准换成另一个人；要给别人登记请用「新增」"
    );
    f.service
        .void_salary_standard(old, "登记错了（编造）")
        .expect("作废");
    let mut edit = f.stored(old).expect("在");
    edit.amount_cents = yuan("160,000.00");
    assert_eq!(
        message_of(
            f.service
                .save_salary_standard(&mut edit)
                .expect_err("改已作废的段")
        ),
        "这段薪酬标准已经作废，不能再修改"
    );

    assert!(f.segments(bing).is_empty(), "被拒时什么都不写");
    assert_eq!(f.stored(old).expect("在").amount_cents, yuan("150,000.00"));
    assert_eq!(f.stored(old).expect("在").employee_id, jia);
    assert_eq!(
        f.audit(codes::audit::REGISTER, codes::entity::SALARY_STANDARD)
            .len()
            + f.audit(codes::audit::MODIFY, codes::entity::SALARY_STANDARD)
                .len(),
        0,
        "被拒时不记日志"
    );
}

/// 新建的一律存成"手工登记"（提交上来的来源、作废标记都不采信）；修改"办内退时生成"的那一段时来源不变。
#[test]
fn a_new_segment_is_stored_as_manual_and_a_modified_one_keeps_its_source() {
    let f = Fixture::new("source");
    let jia = f.employee_in("T0001", "测试甲", None);

    let mut new = f.draft(
        jia,
        PayMethod::Annual,
        "2026-01",
        Some("2027-05"),
        "150,000.00",
    );
    new.source = StandardSource::EarlyRetirement;
    new.voided = true;
    f.save(&mut new);
    let stored = f.stored(new.id).expect("在");
    assert_eq!(
        (stored.source, stored.voided, new.source, new.voided),
        (StandardSource::Manual, false, StandardSource::Manual, false),
        "库里和回填给调用方的都是手工登记、没作废"
    );

    // 办内退时生成的那一段（这里用仓储函数摆出来）：调生活费只改金额，来源不变
    let mut generated = f.draft(jia, PayMethod::Monthly, "2027-06", None, "3,000.00");
    generated.source = StandardSource::EarlyRetirement;
    f.raw(|conn| {
        repo::pay::insert_salary_standard(conn, &mut generated, AT, BY).expect("写薪酬标准")
    });
    let mut edit = f.stored(generated.id).expect("在");
    edit.amount_cents = yuan("3,200.00");
    f.save(&mut edit);
    let stored = f.stored(generated.id).expect("在");
    assert_eq!(
        (stored.source, stored.amount_cents),
        (StandardSource::EarlyRetirement, yuan("3,200.00"))
    );
    let log = f.audit(codes::audit::MODIFY, codes::entity::SALARY_STANDARD);
    assert_eq!(
        log[0].summary,
        "修改 测试甲（T0001）的薪酬标准：自 2027-06 起按固定月金额"
    );
}

// ---------- 提交上来的作废标记 ----------

/// 提交上来 `voided = true` 的一段：作废标记不采信，校验一个不少——重叠、截止早于生效、金额为负照样按字段拒，
/// 什么都不写、不记日志。领域层的 `check_segments` 只看没作废的段，所以服务层要先规范化（作废标记清掉、来源定好）
/// 再校验，查的是要存的那一份，不是调用方传来的那一份。
#[test]
fn a_submitted_voided_flag_is_ignored_so_every_check_still_runs() {
    let f = Fixture::new("voided_flag");
    let jia = f.employee_in("T0001", "测试甲", None);
    let first = f.standard_in(
        jia,
        PayMethod::Annual,
        "2026-01",
        Some("2026-06"),
        "150,000.00",
    );
    let second = f.standard_in(jia, PayMethod::Annual, "2027-01", None, "160,000.00");
    let untouched = f.shape_of(jia);

    // 和前后两段都重叠
    let mut overlapping = f.draft(
        jia,
        PayMethod::Monthly,
        "2026-06",
        Some("2027-06"),
        "5,000.00",
    );
    overlapping.voided = true;
    let message = overlap_of(
        f.service
            .save_salary_standard(&mut overlapping)
            .expect_err("带作废标记的重叠段照样被拒"),
    );
    assert!(
        message.contains("自 2026-01 起和自 2026-06 起的两段薪酬标准时间上重叠"),
        "{message}"
    );

    // 截止早于生效
    let mut reversed = f.draft(
        jia,
        PayMethod::Monthly,
        "2028-05",
        Some("2028-04"),
        "5,000.00",
    );
    reversed.voided = true;
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut reversed)
            .expect_err("带作废标记、截止早于生效照样被拒"),
    );
    assert_eq!(issues[0].field, Some(FIELD_EFFECTIVE_TO), "{issues:?}");

    // 金额为负：按字段给领域层那句话，不是数据库的 CHECK 约束
    let mut negative = f.draft(jia, PayMethod::Monthly, "2028-05", None, "-1.00");
    negative.voided = true;
    let issues = issues_of(
        f.service
            .save_salary_standard(&mut negative)
            .expect_err("带作废标记的负数照样被拒"),
    );
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, Some(FIELD_AMOUNT), "{issues:?}");
    assert!(
        issues[0].message.contains("不能是负数"),
        "{}",
        issues[0].message
    );

    assert_eq!(
        (overlapping.id.0, reversed.id.0, negative.id.0),
        (0, 0, 0),
        "被拒时编号不回填"
    );
    assert_eq!(f.shape_of(jia), untouched, "被拒时库里的段一个都不动");
    assert_eq!(
        f.audit(codes::audit::REGISTER, codes::entity::SALARY_STANDARD)
            .len()
            + f.audit(codes::audit::MODIFY, codes::entity::SALARY_STANDARD)
                .len(),
        0,
        "被拒时不记日志"
    );
    // 原来的两段照常取得到（没有被存进一段重叠的）
    assert_eq!(f.current_id(jia, "2026-06"), Some(first));
    assert_eq!(f.current_id(jia, "2027-01"), Some(second));

    // 合法的一段带着 voided = true 提交：照常保存，库里和回填给调用方的都是没作废
    let mut valid = f.draft(
        jia,
        PayMethod::Monthly,
        "2026-07",
        Some("2026-12"),
        "5,000.00",
    );
    valid.voided = true;
    f.save(&mut valid);
    assert_eq!(
        (f.stored(valid.id).expect("在").voided, valid.voided),
        (false, false)
    );

    // 修改时提交的作废标记同样不采信：段还是没作废的，别的内容照常改
    let mut edit = f.stored(valid.id).expect("在");
    edit.voided = true;
    edit.note = "测试备注（编造）".to_string();
    f.save(&mut edit);
    let stored = f.stored(valid.id).expect("在");
    assert_eq!(
        (stored.voided, stored.note.as_str()),
        (false, "测试备注（编造）")
    );
}
