//! S3 的验收：社保公积金的服务层用例（`hr_app::pay::social`）——参保信息、缴费基数、批量调整的先看后写、
//! "上年度月平均应发"参考值、欠款的查询与手工收回、社保参数走 `save_pay_rule`，以及"启用自动计算"
//! （二期第 2 步开发方案 1.4.1，工作包 S3）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例。员工档案、部门、工资月份、名单、格子、欠款记录用
//! `hr-storage` 的仓储函数直接写进同一个数据文件（编造的数据）；已封账的月份直接把状态改成"已封账"
//! （封账本身是别的包的用例，这里只要它的效果）。工资规则页的保存用例（`save_pay_rule`）是现成的，
//! 社保键的坏值拒收、好值存得进就照它测。
//!
//! 人名、工号、身份证号全部编造（"测试甲"……、不存在的地址码 `000000`）；金额都是说明用的数，
//! 期望值写成 `yuan("…")` 以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::social::{FIELD_AMOUNT, FIELD_EMPLOYEE, FIELD_END_MONTH};
use hr_app::pay::view::{
    ArrearsFlow, BaseBatchPlan, BaseBatchRow, EntryChange, EntrySource, SocialEnrollmentRow,
    SocialFilter,
};
use hr_app::{AppError, HrService};
use hr_domain::DomainError;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{
    AuditEntry, Department, DepartmentId, Employee, EmployeeId, EmployeeInput, ItemStatus, Unit,
    UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::codes::pay_item;
use hr_domain::pay_model::{
    ArrearsSource, EnrollStatus, EntryOrigin, JoinSource, PayEntry, PayEntryId, PayMember,
    PayMemberId, PayMethod, PayMonth, PayPeriod, PayPeriodId, PayRule, PayRuleId, PeriodStatus,
    SalaryStandard, SalaryStandardId, SocialArrears, SocialArrearsId, SocialBase, SocialBaseId,
    SocialEnrollment, SocialEnrollmentId, SocialKind, StandardSource, TaxPeriod,
};
use hr_domain::pay_rule::{self, keys};
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（预置、日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";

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
    YearMonth::parse(text).expect("测试年月有效")
}

fn pay_month(text: &str) -> PayMonth {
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

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_social_{tag}_{}",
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
// 字段按这个顺序声明：Rust 按声明顺序释放字段，服务（连同它打开的连接）先关掉，临时目录才删得掉
// （Windows 上文件被占用着删不了）。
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

    /// 建一个测试单位和它下面的几个部门：`(编码, 名称)`，返回各部门的编号。
    fn departments(&self, specs: &[(&str, &str)]) -> Vec<DepartmentId> {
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
                .enumerate()
                .map(|(index, (code, name))| {
                    let mut department = Department {
                        id: DepartmentId(0),
                        unit_id: unit.id,
                        parent_id: None,
                        code: code.to_string(),
                        name: name.to_string(),
                        sort_order: index as u32 + 1,
                        status: ItemStatus::Active,
                    };
                    repo::org::insert_department(conn, &mut department, AT, BY).expect("写部门");
                    department.id
                })
                .collect()
        })
    }

    /// 登记一个人：最初入职日期和进入本公司时间都是 2015-07-01，在岗。身份证号用不存在的地址码，
    /// 全部编造。
    fn employee(&self, employee_no: &str, name: &str) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: Some(day("2015-07-01")),
                first_entry_date: Some(day("2015-07-01")),
                employment_status: codes::status::ON_DUTY.to_string(),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 一段还没保存的参保信息（编号是 0）：`to` 是截止月份，`None` 是一直有效。
    fn enrollment_draft(
        &self,
        employee: EmployeeId,
        kind: SocialKind,
        status: EnrollStatus,
        from: &str,
        to: Option<&str>,
    ) -> SocialEnrollment {
        SocialEnrollment {
            id: SocialEnrollmentId(0),
            employee_id: employee,
            kind,
            status,
            start_month: ym(from),
            end_month: to.map(ym),
            note: String::new(),
            voided: false,
        }
    }

    /// 一段还没保存的缴费基数（编号是 0）；金额以元为单位给。
    fn base_draft(
        &self,
        employee: EmployeeId,
        kind: SocialKind,
        from: &str,
        to: Option<&str>,
        amount: &str,
    ) -> SocialBase {
        SocialBase {
            id: SocialBaseId(0),
            employee_id: employee,
            kind,
            base_cents: yuan(amount),
            start_month: ym(from),
            end_month: to.map(ym),
            note: String::new(),
            voided: false,
        }
    }

    /// 某人库里的全部参保信息（含作废的），按起始月份、编号排列。
    fn enrollment_rows(&self, employee: EmployeeId) -> Vec<SocialEnrollment> {
        self.raw(|conn| {
            let mut rows =
                repo::social::social_enrollments(conn, Some(employee), true).expect("读参保信息");
            rows.sort_by(|left, right| {
                (left.start_month, left.id).cmp(&(right.start_month, right.id))
            });
            rows
        })
    }

    /// 某人库里的全部基数段（含作废的），按起始月份、编号排列；带起止和金额的"形状"。
    fn base_shapes(&self, employee: EmployeeId) -> Vec<(YearMonth, Option<YearMonth>, i64, bool)> {
        self.raw(|conn| {
            let mut rows = repo::social::social_bases(conn, Some(employee), true).expect("读基数");
            rows.sort_by(|left, right| {
                (left.start_month, left.id).cmp(&(right.start_month, right.id))
            });
            rows.into_iter()
                .map(|row| (row.start_month, row.end_month, row.base_cents, row.voided))
                .collect()
        })
    }

    /// 直接写一个编辑中的工资月份（新建月份的用例要过名单规则，这里只要一个能挂记录的月份）。
    fn open_month(&self, month: &str) -> PayPeriod {
        self.raw(|conn| {
            let mut period = PayPeriod {
                id: PayPeriodId(0),
                month: pay_month(month),
                planned_pay_date: day(&format!("{month}-10")),
                actual_pay_date: None,
                tax_period: TaxPeriod::parse(month).expect("测试税款所属期有效"),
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
            repo::pay::insert_pay_period(conn, &mut period, AT, BY).expect("写工资月份");
            period
        })
    }

    /// 某个月份记录的现值。
    fn period(&self, month: &str) -> PayPeriod {
        self.raw(|conn| {
            repo::pay::pay_period_by_month(conn, pay_month(month))
                .expect("取月份")
                .expect("月份已经建了")
        })
    }

    /// 把某人加进某个月的名单（计发与否由 `included` 定）。
    fn member(&self, period_id: PayPeriodId, employee: EmployeeId, included: bool) -> PayMemberId {
        self.raw(|conn| {
            let mut member = PayMember {
                id: PayMemberId(0),
                period_id,
                employee_id: employee,
                pay_method: PayMethod::Annual,
                included,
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
            };
            repo::pay::insert_pay_member(conn, &mut member, AT, BY).expect("写名单");
            member.id
        })
    }

    /// 某个工资项目。
    fn item_id(&self, code: &str) -> i64 {
        self.raw(|conn| {
            repo::pay::pay_items(conn)
                .expect("读工资项目")
                .into_iter()
                .find(|item| item.code == code)
                .unwrap_or_else(|| panic!("没有工资项目 {code}"))
                .id
                .0
        })
    }

    /// 给名单成员写一格（金额单位"分"）。
    fn put_cell(&self, member: PayMemberId, code: &str, cents: Option<i64>, origin: EntryOrigin) {
        let item_id = self.item_id(code);
        self.raw(|conn| {
            let mut entry = PayEntry {
                id: PayEntryId(0),
                member_id: member,
                item_id: hr_domain::pay_model::PayItemId(item_id),
                amount_cents: cents,
                system_cents: None,
                text_value: String::new(),
                origin,
            };
            repo::pay::insert_pay_entry(conn, &mut entry, AT, BY).expect("写格子");
        });
    }

    /// 某人某项目的格：（生效的金额，系统数，来源）；没有这一格返回 `None`。
    fn cell(
        &self,
        member: PayMemberId,
        code: &str,
    ) -> Option<(Option<i64>, Option<i64>, EntryOrigin)> {
        let item_id = self.item_id(code);
        self.raw(|conn| {
            repo::pay::pay_entries_of(conn, member)
                .expect("读格子")
                .into_iter()
                .find(|entry| entry.item_id.0 == item_id)
                .map(|entry| (entry.amount_cents, entry.system_cents, entry.origin))
        })
    }

    /// 把一个编辑中的月份直接改成已封账（封账本身的用例在别的包，这里只要它的效果）。
    fn close_month(&self, month: &str) {
        self.raw(|conn| {
            let mut period = repo::pay::pay_period_by_month(conn, pay_month(month))
                .expect("取月份")
                .expect("月份已经建了");
            assert_eq!(period.status, PeriodStatus::Open, "只有编辑中的月份能封账");
            period.status = PeriodStatus::Closed;
            period.closed_at = AT.to_string();
            period.closed_by = BY.to_string();
            repo::pay::update_pay_period(conn, &period, AT, BY).expect("直接改成已封账");
        })
    }

    /// 登记一版参数。
    fn rule(&self, key: &str, effective: &str, value: &str) -> PayRuleId {
        self.raw(|conn| {
            let mut rule = PayRule {
                id: PayRuleId(0),
                rule_key: key.to_string(),
                effective_from: ym(effective),
                value_text: value.to_string(),
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写参数");
            rule.id
        })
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

    /// 登记一段年薪制薪酬标准（装配输入要用：没有标准的人算不出来，那是另一种问题）。
    fn standard(&self, employee: EmployeeId, from: &str, amount: &str) -> SalaryStandardId {
        self.raw(|conn| {
            let mut standard = SalaryStandard {
                id: SalaryStandardId(0),
                employee_id: employee,
                method: PayMethod::Annual,
                effective_from: ym(from),
                effective_to: None,
                amount_cents: yuan(amount),
                source: StandardSource::Manual,
                note: String::new(),
                voided: false,
            };
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
            standard.id
        })
    }

    /// 直接写一笔欠款记录，返回编号。
    fn arrears_in(
        &self,
        period_id: PayPeriodId,
        employee: EmployeeId,
        source: ArrearsSource,
        amount: &str,
    ) -> SocialArrearsId {
        self.raw(|conn| {
            let mut record = SocialArrears {
                id: SocialArrearsId(0),
                employee_id: employee,
                period_id,
                amount_cents: yuan(amount),
                source,
                reason: "测试欠款（编造）".to_string(),
                voided: false,
                void_reason: String::new(),
            };
            repo::social::insert_social_arrears(conn, &mut record, AT, BY).expect("写欠款");
            record.id
        })
    }

    /// 操作日志（新的在前）。
    fn audit_entries(&self) -> Vec<AuditEntry> {
        self.raw(|conn| repo::system::audit_log(conn, None, 200).expect("读操作日志"))
    }

    /// 某人名下全部补差记录的条数（含作废的）：手工收回不该产生任何一条。
    fn all_adjustment_count(&self, employee: EmployeeId) -> usize {
        self.raw(|conn| {
            repo::pay::pay_adjustments(conn, None, Some(employee), true)
                .expect("读补差")
                .len()
        })
    }
}

// ---------- 参保信息：登记、重叠、修改、作废、筛选 ----------

/// 同人同险种段重叠被拦、月份倒置和查无此人是按字段报回的问题、修改和作废只打标记不删行、
/// 清单按筛选条件出、日志无金额。
#[test]
fn enrollment_save_overlap_void_and_filter() {
    let f = Fixture::new("enroll");
    let departments = f.departments(&[("CW", "财务部（编造）"), ("RS", "人事部（编造）")]);
    let jia = f.employee("T0001", "测试甲");
    let yi = f.employee("T0002", "测试乙");

    // 登记：编号回填，清单里翻译好了工号姓名部门
    let mut draft =
        f.enrollment_draft(jia, SocialKind::Pension, EnrollStatus::Own, "2027-01", None);
    f.service.save_enrollment(&mut draft).expect("登记参保");
    assert!(draft.id.0 > 0, "编号回填");
    let rows = f
        .service
        .enrollments(SocialFilter::new())
        .expect("读参保清单");
    assert_eq!(rows.len(), 1);
    let SocialEnrollmentRow {
        enrollment,
        employee_no,
        name,
        department,
    } = &rows[0];
    assert_eq!(enrollment.kind, SocialKind::Pension);
    assert_eq!(employee_no, "T0001");
    assert_eq!(name, "测试甲");
    assert_eq!(department, "");

    // 段重叠（同人同险种）被拦：整段的问题，不针对表单某一栏
    let mut overlap =
        f.enrollment_draft(jia, SocialKind::Pension, EnrollStatus::Own, "2027-06", None);
    let error = f
        .service
        .save_enrollment(&mut overlap)
        .expect_err("重叠要被拦");
    let message = match error {
        AppError::Domain(error) => {
            assert_eq!(error.field, Some(hr_app::pay::social::FIELD_SEGMENT));
            error.message
        }
        other => panic!("重叠应当是整段的问题，实际是 {other:?}"),
    };
    assert!(message.contains("重叠"), "{message}");
    // 别的险种不冲突
    let mut medical =
        f.enrollment_draft(jia, SocialKind::Medical, EnrollStatus::Own, "2027-06", None);
    f.service
        .save_enrollment(&mut medical)
        .expect("另一险种不重叠");

    // 月份倒置：按字段报回（截止月份一栏）
    let mut reversed = f.enrollment_draft(
        yi,
        SocialKind::Pension,
        EnrollStatus::Own,
        "2027-06",
        Some("2027-01"),
    );
    let issues = issues_of(
        f.service
            .save_enrollment(&mut reversed)
            .expect_err("倒置要被拦"),
    );
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, Some(FIELD_END_MONTH));

    // 查无此人：按字段报回（人员一栏）
    let mut ghost = f.enrollment_draft(
        EmployeeId(424242),
        SocialKind::Pension,
        EnrollStatus::Own,
        "2027-01",
        None,
    );
    let issues = issues_of(
        f.service
            .save_enrollment(&mut ghost)
            .expect_err("查无此人要被拦"),
    );
    assert_eq!(issues[0].field, Some(FIELD_EMPLOYEE));

    // 修改：状态改掉；换险种、换人被拒
    let mut edited = f.enrollment_draft(
        jia,
        SocialKind::Pension,
        EnrollStatus::OtherUnit,
        "2027-01",
        None,
    );
    edited.id = draft.id;
    f.service.save_enrollment(&mut edited).expect("修改参保");
    let stored = &f.enrollment_rows(jia)[0];
    assert_eq!(stored.status, EnrollStatus::OtherUnit);
    let mut wrong_kind =
        f.enrollment_draft(jia, SocialKind::Medical, EnrollStatus::Own, "2027-01", None);
    wrong_kind.id = draft.id;
    let message = message_of(
        f.service
            .save_enrollment(&mut wrong_kind)
            .expect_err("换险种要被拦"),
    );
    assert!(message.contains("险种"), "{message}");

    // 作废：要原因；打了标记、行还在；再作废被拒
    let message = message_of(
        f.service
            .void_enrollment(draft.id, "  ")
            .expect_err("原因必填"),
    );
    assert!(message.contains("原因"), "{message}");
    f.service
        .void_enrollment(draft.id, "登记错了（编造）")
        .expect("作废参保");
    assert!(f.enrollment_rows(jia)[0].voided, "只打标记，不删行");
    let message = message_of(
        f.service
            .void_enrollment(draft.id, "再作废一次")
            .expect_err("已经作废"),
    );
    assert!(message.contains("已经作废"), "{message}");

    // 筛选：默认不含作废的；含作废的能看到；按险种、状态、部门筛
    let visible = f
        .service
        .enrollments(SocialFilter::new())
        .expect("读参保清单");
    assert_eq!(visible.len(), 1, "作废的默认不列");
    assert_eq!(visible[0].enrollment.kind, SocialKind::Medical);
    let all = f
        .service
        .enrollments(SocialFilter {
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("读参保清单");
    assert_eq!(all.len(), 2);
    let pensions = f
        .service
        .enrollments(SocialFilter {
            kind: Some(SocialKind::Pension),
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("按险种筛");
    assert_eq!(pensions.len(), 1);
    let others = f
        .service
        .enrollments(SocialFilter {
            status: Some(EnrollStatus::OtherUnit),
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("按状态筛");
    assert_eq!(others.len(), 1);
    let finance = f
        .service
        .enrollments(SocialFilter {
            departments: vec![departments[0]],
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("按部门筛");
    assert!(finance.is_empty(), "两个测试人都没有部门");

    // 日志：register / modify / void，对象 social_enrollment；参保信息没有金额，摘要也没有数字金额
    let entries = f.audit_entries();
    let of_this = |entity: &str| {
        entries
            .iter()
            .filter(|entry| entry.entity_type == entity)
            .collect::<Vec<_>>()
    };
    let enrollment_logs = of_this(codes::entity::SOCIAL_ENROLLMENT);
    assert_eq!(
        enrollment_logs.len(),
        4,
        "登记、修改、作废各一条：{:?}",
        enrollment_logs
            .iter()
            .map(|entry| entry.summary.as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        enrollment_logs
            .iter()
            .any(|entry| entry.action == codes::audit::REGISTER)
    );
    assert!(
        enrollment_logs
            .iter()
            .any(|entry| entry.action == codes::audit::MODIFY)
    );
    assert!(
        enrollment_logs
            .iter()
            .any(|entry| entry.action == codes::audit::VOID)
    );
    let void_log = enrollment_logs
        .iter()
        .find(|entry| entry.action == codes::audit::VOID)
        .expect("有作废日志");
    assert!(
        void_log.summary.contains("登记错了"),
        "{}",
        void_log.summary
    );
    assert_eq!(void_log.actor, BY);
}

// ---------- 缴费基数：金额为负被拦、作废不删行、参考值说明 ----------

#[test]
fn base_save_negative_amount_void_and_reference_note() {
    let f = Fixture::new("base");
    let jia = f.employee("T0001", "测试甲");

    // 金额为负：按字段报回（基数一栏）
    let mut negative = f.base_draft(jia, SocialKind::Pension, "2027-01", None, "-100.00");
    let issues = issues_of(
        f.service
            .save_social_base(&mut negative)
            .expect_err("负数要被拦"),
    );
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, Some(FIELD_AMOUNT));

    // 正常登记；重叠被拦；截止早于起始被拦
    let mut draft = f.base_draft(jia, SocialKind::Pension, "2027-01", None, "4,403.00");
    f.service.save_social_base(&mut draft).expect("登记基数");
    assert!(draft.id.0 > 0, "编号回填");
    let mut overlap = f.base_draft(jia, SocialKind::Pension, "2027-06", None, "5,000.00");
    let error = f
        .service
        .save_social_base(&mut overlap)
        .expect_err("重叠要被拦");
    assert!(message_of(error).contains("重叠"));
    let mut reversed = f.base_draft(jia, SocialKind::Hpf, "2027-06", Some("2027-01"), "5,000.00");
    let issues = issues_of(
        f.service
            .save_social_base(&mut reversed)
            .expect_err("倒置要被拦"),
    );
    assert_eq!(issues[0].field, Some(FIELD_END_MONTH));

    // 作废：行还在、标了 voided
    f.service
        .void_social_base(draft.id, "基数录错了一位（编造）")
        .expect("作废基数");
    assert!(f.base_shapes(jia)[0].3, "只打标记，不删行");
    let message = message_of(
        f.service
            .void_social_base(draft.id, "再作废一次")
            .expect_err("已经作废"),
    );
    assert!(message.contains("已经作废"), "{message}");

    // 清单：作废的默认不列；参考值列里"上一年度还没有已封账月份"时带说明
    let rows = f
        .service
        .social_bases(SocialFilter::new())
        .expect("读基数清单");
    assert!(rows.is_empty(), "作废的默认不列");
    let rows = f
        .service
        .social_bases(SocialFilter {
            include_voided: true,
            ..SocialFilter::new()
        })
        .expect("读基数清单");
    assert_eq!(rows.len(), 1);
    let reference = &rows[0].prev_year_avg;
    assert_eq!(reference.total_cents, 0);
    assert_eq!(reference.months, 0);
    assert_eq!(reference.avg_cents, None);
    assert!(
        !reference.note.is_empty(),
        "没有已封账月份时带说明：{}",
        reference.note
    );

    // 日志：register / void，对象 social_base，摘要不写金额（4,403.00 的基数、4403 的分数都不出现）
    let entries = f.audit_entries();
    let base_logs = entries
        .iter()
        .filter(|entry| entry.entity_type == codes::entity::SOCIAL_BASE)
        .collect::<Vec<_>>();
    assert_eq!(base_logs.len(), 2, "登记、作废各一条");
    assert!(
        base_logs
            .iter()
            .all(|entry| !entry.summary.contains("4403"))
    );
    assert!(
        base_logs
            .iter()
            .all(|entry| !entry.summary.contains("4,403"))
    );
    assert!(
        base_logs
            .iter()
            .any(|entry| entry.summary.contains("缴费基数：自 2027-01 起")),
        "{:?}",
        base_logs
            .iter()
            .map(|entry| entry.summary.as_str())
            .collect::<Vec<_>>()
    );
}

// ---------- 批量调整：先看后写 ----------

/// 预览逐人列出旧段怎么截止、新段怎么起；写入与预览一致；预览之后数据变了写入被拒；
/// 范围里有人不在册、金额为负被拒；有问题的行整批不写。
#[test]
fn batch_adjust_preview_matches_write_and_rejects_when_changed() {
    let f = Fixture::new("batch");
    let jia = f.employee("T0001", "测试甲");
    let yi = f.employee("T0002", "测试乙");
    let ding = f.employee("T0004", "测试丁");

    // 甲有现行的一段（2027-01 起、一直有效）；丁恰好在新起始月上已经有一段（有问题的行）
    let mut existing = f.base_draft(jia, SocialKind::Pension, "2027-01", None, "4,403.00");
    f.service
        .save_social_base(&mut existing)
        .expect("摆好甲的现行段");
    let mut same_start = f.base_draft(ding, SocialKind::Pension, "2027-04", None, "6,000.00");
    f.service
        .save_social_base(&mut same_start)
        .expect("摆好丁的同起始段");

    let plan_without_expected = BaseBatchPlan {
        employees: vec![jia, yi, ding],
        kinds: vec![SocialKind::Pension],
        base_cents: yuan("5,000.00"),
        start_month: ym("2027-04"),
        note: "批量调整（编造）".to_string(),
        expected: Vec::new(),
    };

    // 预览：甲的旧段截到 2027-03、乙的新段直接起、丁的行有问题；只读，库没变
    let preview = f
        .service
        .preview_base_batch(&plan_without_expected)
        .expect("预览");
    assert_eq!(preview.rows.len(), 3);
    assert_eq!(preview.error_rows, 1);
    assert_eq!(preview.employees, 3);
    let row_of = |employee: EmployeeId| {
        preview
            .rows
            .iter()
            .find(|row| row.employee == employee)
            .expect("预览里有这一行")
    };
    let jia_row = row_of(jia);
    assert_eq!(
        jia_row
            .old
            .as_ref()
            .map(|old| (old.start_month, old.end_month, old.base_cents)),
        Some((ym("2027-01"), None, yuan("4,403.00"))),
        "甲的现行段进预览"
    );
    assert_eq!(
        jia_row.cut_to,
        Some(ym("2027-03")),
        "甲的旧段截到新段前一月"
    );
    assert_eq!(row_of(yi).old, None, "乙没有现行段");
    assert_eq!(row_of(yi).cut_to, None);
    assert!(
        row_of(ding)
            .problem
            .as_ref()
            .is_some_and(|text| text.contains("已经有一段")),
        "丁的行有问题：{:?}",
        row_of(ding).problem
    );
    assert_eq!(f.base_shapes(jia).len(), 1, "预览不写库");

    // 没预览就写入：被拒
    let message = message_of(
        f.service
            .batch_adjust_bases(&plan_without_expected)
            .expect_err("没预览要被拒"),
    );
    assert!(message.contains("预览"), "{message}");

    // 预览之后、写入之前，把乙名下加了一段基数（数据变了）：带着预览的行去写入，被拒
    let preview = f
        .service
        .preview_base_batch(&plan_without_expected)
        .expect("预览");
    let mut changed = f.base_draft(yi, SocialKind::Pension, "2027-04", None, "9,999.00");
    f.service
        .save_social_base(&mut changed)
        .expect("预览后有人改了乙的基数");
    let message = message_of(
        f.service
            .batch_adjust_bases(&BaseBatchPlan {
                expected: preview.rows.clone(),
                ..plan_without_expected.clone()
            })
            .expect_err("预览之后数据变了要被拒"),
    );
    assert!(message.contains("重新预览"), "{message}");
    self::clean_base(&f, changed.id);

    // 正常的先看后写：预览 → 把预览的行原样放进计划 → 写入
    let preview = f
        .service
        .preview_base_batch(&plan_without_expected)
        .expect("重新预览");
    let rows: Vec<BaseBatchRow> = preview.rows.clone();
    assert_eq!(preview.error_rows, 1, "丁的行还有问题");
    let plan = BaseBatchPlan {
        expected: rows,
        ..plan_without_expected.clone()
    };
    // 有问题的行整批不写：先把丁从范围里去掉再写
    let plan_ok = BaseBatchPlan {
        employees: vec![jia, yi],
        ..plan.clone()
    };
    let preview_ok = f.service.preview_base_batch(&plan_ok).expect("预览");
    assert_eq!(preview_ok.error_rows, 0);
    let report = f
        .service
        .batch_adjust_bases(&BaseBatchPlan {
            expected: preview_ok.rows.clone(),
            ..plan_ok.clone()
        })
        .expect("写入");
    assert_eq!(report.written, 2);
    assert_eq!(report.employees, 2);
    assert_eq!(report.start_month, ym("2027-04"));

    // 写入与预览一致：甲的旧段截止到 2027-03、新段自 2027-04 一直有效；乙只有新段
    let jia_shapes = f.base_shapes(jia);
    assert_eq!(
        jia_shapes,
        vec![
            (ym("2027-01"), Some(ym("2027-03")), yuan("4,403.00"), false),
            (ym("2027-04"), None, yuan("5,000.00"), false),
        ],
        "旧段截止、新段接上"
    );
    assert_eq!(
        f.base_shapes(yi)
            .into_iter()
            .filter(|(_, _, _, voided)| !voided)
            .collect::<Vec<_>>(),
        vec![(ym("2027-04"), None, yuan("5,000.00"), false)],
        "乙只有新段（刚才为制造「数据变了」摆的 9,999.00 那段已经作废）"
    );
    assert_eq!(
        f.base_shapes(ding).len(),
        1,
        "丁不在这次的写入范围里，他那段没动"
    );

    // 范围里有人不在册、金额为负：整批被拒
    let ghost_plan = BaseBatchPlan {
        employees: vec![EmployeeId(424242)],
        ..plan_ok.clone()
    };
    let message = message_of(
        f.service
            .preview_base_batch(&ghost_plan)
            .expect_err("不在册要被拒"),
    );
    assert!(message.contains("不在册"), "{message}");
    let negative_plan = BaseBatchPlan {
        base_cents: yuan("-1.00"),
        ..plan_ok.clone()
    };
    let message = message_of(
        f.service
            .preview_base_batch(&negative_plan)
            .expect_err("负数要被拒"),
    );
    assert!(message.contains("负数"), "{message}");

    // 日志：一条，register + social_base，写人数、险种数和起始月，不写金额（5000 / 5,000.00 不出现）
    let entries = f.audit_entries();
    let batch_logs = entries
        .iter()
        .filter(|entry| entry.entity_type == codes::entity::SOCIAL_BASE)
        .filter(|entry| entry.summary.contains("批量调整"))
        .collect::<Vec<_>>();
    assert_eq!(
        batch_logs.len(),
        1,
        "{:?}",
        entries
            .iter()
            .map(|entry| entry.summary.as_str())
            .collect::<Vec<_>>()
    );
    let summary = &batch_logs[0].summary;
    assert!(summary.contains("2 人 1 个险种"), "{summary}");
    assert!(summary.contains("自 2027-04 起"), "{summary}");
    assert!(
        !summary.contains("5000") && !summary.contains("5,000"),
        "{summary}"
    );
}

/// 测试里撤掉一段刚摆的基数（"预览之后数据变了"那一步用完要把乙的基数撤掉，后面的写入才干净）。
fn clean_base(f: &Fixture, id: SocialBaseId) {
    f.service
        .void_social_base(id, "测试撤掉（编造）")
        .expect("撤掉基数");
}

// ---------- 参考值：上年度月平均应发 ----------

/// 合计只数已封账月份里"有数"的月份；开放月份、别的年份、没有应发记录的月份都不算；
/// 月平均四舍五入到分；没有已封账月份的人拿到零和一句说明。
#[test]
fn prev_year_avg_counts_closed_months_with_amounts() {
    let f = Fixture::new("prev_year");
    let jia = f.employee("T0001", "测试甲");
    let yi = f.employee("T0002", "测试乙");

    // 2026-03（已封账，应发 1,000.00）、2026-05（已封账，应发 2,000.01）、2026-12（没封账，不算）、
    // 2027-01（已封账但属于下一年度，不算）
    for (month, amount) in [("2026-03", Some("1,000.00")), ("2026-05", Some("2,000.01"))] {
        let period = f.open_month(month);
        let member = f.member(period.id, jia, true);
        f.put_cell(
            member,
            pay_item::GROSS_PAY,
            amount.map(yuan),
            EntryOrigin::Manual,
        );
        f.close_month(month);
    }
    let open = f.open_month("2026-12");
    let open_member = f.member(open.id, jia, true);
    f.put_cell(
        open_member,
        pay_item::GROSS_PAY,
        Some(yuan("9,999.99")),
        EntryOrigin::Manual,
    );
    let next_year = f.open_month("2027-01");
    let next_year_member = f.member(next_year.id, jia, true);
    f.put_cell(
        next_year_member,
        pay_item::GROSS_PAY,
        Some(yuan("8,700.00")),
        EntryOrigin::Manual,
    );
    f.close_month("2027-01");

    // 合计 3,000.01、两个月、月平均 1,500.01（1,500.005 四舍五入到分）
    let avg = f.service.prev_year_avg_gross(jia, 2026).expect("取参考值");
    assert_eq!(avg.year, 2026);
    assert_eq!(avg.total_cents, yuan("3,000.01"));
    assert_eq!(avg.months, 2);
    assert_eq!(avg.avg_cents, Some(yuan("1,500.01")));
    assert!(avg.note.is_empty(), "算得出的时候没有说明：{}", avg.note);

    // 乙没有记录：零和说明
    let avg = f.service.prev_year_avg_gross(yi, 2026).expect("取参考值");
    assert_eq!(avg.total_cents, 0);
    assert_eq!(avg.months, 0);
    assert_eq!(avg.avg_cents, None);
    assert!(avg.note.contains("2026"), "{}", avg.note);

    // 清单里的参考值列同源：按"今天的上一年"取，和显式传年份的用例算的是同一个数
    let mut draft = f.base_draft(jia, SocialKind::Pension, "2027-01", None, "4,403.00");
    f.service.save_social_base(&mut draft).expect("登记基数");
    let rows = f
        .service
        .social_bases(SocialFilter::new())
        .expect("读基数清单");
    assert_eq!(rows.len(), 1);
    let listing_year = hr_domain::clock::today().year() - 1;
    let expected = f
        .service
        .prev_year_avg_gross(jia, listing_year)
        .expect("取同一年的参考值");
    assert_eq!(
        rows[0].prev_year_avg, expected,
        "清单里的参考值和显式取的是同一口径"
    );
}

// ---------- 欠款：余额、手工收回、作废 ----------

#[test]
fn arrears_recover_and_void_follow_the_ledger_rules() {
    let f = Fixture::new("arrears");
    let jia = f.employee("T0001", "测试甲");
    let month = f.open_month("2027-01");
    f.open_month("2027-02");

    // 余额为 0 时收回被拒（金额超过余额）
    let message = message_of(
        f.service
            .record_manual_recover(
                jia,
                pay_month("2027-01"),
                yuan("300.00"),
                "本人交现金（编造）",
            )
            .expect_err("没有欠款收不回"),
    );
    assert!(message.contains("余额"), "{message}");

    // 摆欠款：两笔手工 + 一笔自动（自动的不能单独作废）；封账前再在 2027-02 摆一笔（等下试触发器）
    let first = f.arrears_in(month.id, jia, ArrearsSource::Manual, "500.00");
    let _second = f.arrears_in(month.id, jia, ArrearsSource::Manual, "400.00");
    let auto = f.arrears_in(month.id, jia, ArrearsSource::Auto, "7.00");
    let closed_month_arrears =
        f.arrears_in(f.period("2027-02").id, jia, ArrearsSource::Manual, "10.00");
    assert_eq!(
        f.service.arrears_balance(jia).expect("取余额"),
        yuan("917.00")
    );

    // 手工收回：余额减、台账里落一行负数（source = manual）；不写补差记录、不动工资
    f.service
        .record_manual_recover(
            jia,
            pay_month("2027-01"),
            yuan("300.00"),
            "本人交现金（编造）",
        )
        .expect("收回一笔");
    assert_eq!(
        f.service.arrears_balance(jia).expect("取余额"),
        yuan("617.00")
    );
    // 收回**不走工资**：这个人名下一笔补差记录都没有（实发因此一格不变）
    assert_eq!(f.all_adjustment_count(jia), 0, "手工收回不写补差记录");
    // 台账里多了一行负数（手工收回）
    let recovery_row = f
        .raw(|conn| {
            repo::social::social_arrears_list(conn, None, Some(jia), false).expect("读台账")
        })
        .into_iter()
        .find(|record| record.amount_cents < 0)
        .expect("有一行负数的手工收回");
    assert_eq!(recovery_row.amount_cents, -yuan("300.00"));
    assert_eq!(recovery_row.source, ArrearsSource::Manual);
    assert_eq!(recovery_row.period_id, month.id);

    // 清单：收回的负数行按"收回"的流水列出，来源文字是"手工收回"；最早未还月份只看正数行
    let rows = f.service.arrears_list().expect("读欠款清单");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.employee_no, "T0001");
    assert_eq!(row.name, "测试甲");
    assert_eq!(row.balance_cents, yuan("617.00"));
    assert_eq!(row.earliest_month, Some(pay_month("2027-01")));
    let flows: Vec<(PayMonth, ArrearsFlow, i64)> = row
        .entries
        .iter()
        .map(|entry| (entry.month, entry.flow, entry.amount_cents))
        .collect();
    assert_eq!(
        flows,
        vec![
            (pay_month("2027-01"), ArrearsFlow::Produced, yuan("500.00")),
            (pay_month("2027-01"), ArrearsFlow::Produced, yuan("400.00")),
            (pay_month("2027-01"), ArrearsFlow::Produced, yuan("7.00")),
            (
                pay_month("2027-01"),
                ArrearsFlow::Recovered,
                -yuan("300.00")
            ),
            (pay_month("2027-02"), ArrearsFlow::Produced, yuan("10.00")),
        ],
        "构成按月份先后：四笔产生、一笔收回（负数行）"
    );
    assert_eq!(row.entries[3].source_label, "手工收回");

    // 金额超过余额被拒；金额不是正数被拒；月份不是编辑中被拒；原因必填
    let message = message_of(
        f.service
            .record_manual_recover(jia, pay_month("2027-01"), yuan("617.01"), "超出余额")
            .expect_err("超过余额要被拒"),
    );
    assert!(message.contains("余额"), "{message}");
    let message = message_of(
        f.service
            .record_manual_recover(jia, pay_month("2027-01"), 0, "零不算收回")
            .expect_err("零金额要被拒"),
    );
    assert!(message.contains("正数"), "{message}");
    f.close_month("2027-02");
    let message = message_of(
        f.service
            .record_manual_recover(jia, pay_month("2027-02"), yuan("1.00"), "挂到已封账的月份")
            .expect_err("已封账月份要被拒"),
    );
    assert!(message.contains("封账"), "{message}");
    let message = message_of(
        f.service
            .record_manual_recover(jia, pay_month("2027-01"), yuan("1.00"), " ")
            .expect_err("原因必填"),
    );
    assert!(message.contains("原因"), "{message}");

    // 作废：auto 的拒；手工行（正的、负的）都能作废——作废一笔收回，这笔欠款恢复未还；
    // 作废要原因；再作废被拒；已封账月份里的行被触发器拦
    let message = message_of(
        f.service
            .void_arrears(auto, "自动的不该单独作废")
            .expect_err("auto 要被拒"),
    );
    assert!(message.contains("自动"), "{message}");
    let message = message_of(f.service.void_arrears(first, " ").expect_err("原因必填"));
    assert!(message.contains("原因"), "{message}");
    f.service
        .void_arrears(recovery_row.id, "收回登记错了（编造）")
        .expect("作废手工收回");
    assert_eq!(
        f.service.arrears_balance(jia).expect("取余额"),
        yuan("917.00"),
        "作废收回后余额恢复：500 + 400 + 7 + 10"
    );
    f.service
        .void_arrears(first, "登记错了（编造）")
        .expect("作废手工欠款");
    assert_eq!(
        f.service.arrears_balance(jia).expect("取余额"),
        yuan("417.00"),
        "再作废一笔产生：400 + 7 + 10"
    );
    let message = message_of(
        f.service
            .void_arrears(first, "再作废")
            .expect_err("已经作废"),
    );
    assert!(message.contains("已经作废"), "{message}");
    let message = message_of(
        f.service
            .void_arrears(closed_month_arrears, "作废已封账月份的欠款")
            .expect_err("已封账月份被触发器拦"),
    );
    assert!(message.contains("封账"), "{message}");

    // 清单（作废的两行不出现）：余额 417，只剩三笔产生，最早未还月份不变
    let rows = f.service.arrears_list().expect("读欠款清单");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.balance_cents, yuan("417.00"));
    assert_eq!(row.earliest_month, Some(pay_month("2027-01")));
    let flows: Vec<(PayMonth, ArrearsFlow, i64)> = row
        .entries
        .iter()
        .map(|entry| (entry.month, entry.flow, entry.amount_cents))
        .collect();
    assert_eq!(
        flows,
        vec![
            (pay_month("2027-01"), ArrearsFlow::Produced, yuan("400.00")),
            (pay_month("2027-01"), ArrearsFlow::Produced, yuan("7.00")),
            (pay_month("2027-02"), ArrearsFlow::Produced, yuan("10.00")),
        ],
        "作废的 500.00 和负数收回行都不出现"
    );

    // 日志：收回是 register、作废是 void，对象 social_arrears；摘要不写金额（300、500、617 等都不出现）
    let entries = f.audit_entries();
    let arrears_logs = entries
        .iter()
        .filter(|entry| entry.entity_type == codes::entity::SOCIAL_ARREARS)
        .collect::<Vec<_>>();
    assert_eq!(arrears_logs.len(), 3, "收回一条、作废两条");
    for log in &arrears_logs {
        assert!(
            !["300", "500", "617", "917", "417"]
                .iter()
                .any(|amount| log.summary.contains(amount)),
            "日志不写金额：{}",
            log.summary
        );
    }
    assert!(
        arrears_logs
            .iter()
            .any(|entry| entry.action == codes::audit::REGISTER
                && entry.summary.contains("收回社保欠款")
                && entry.summary.contains("登记在 2027-01")
                && entry.summary.contains("本人交现金")),
        "{:?}",
        arrears_logs
            .iter()
            .map(|entry| entry.summary.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        arrears_logs
            .iter()
            .filter(|entry| entry.action == codes::audit::VOID)
            .filter(|entry| entry.summary.contains("登记错了")
                || entry.summary.contains("收回登记错了"))
            .count(),
        2,
        "两条作废日志都带着原因"
    );
    // 作废原因写进了记录本身（收回的那一行）
    let void_reason = f.raw(|conn| {
        repo::social::social_arrears(conn, recovery_row.id)
            .expect("读欠款")
            .expect("行还在")
            .void_reason
    });
    assert_eq!(void_reason, "收回登记错了（编造）");
}

// ---------- 缴费参数：社保键走 save_pay_rule ----------

/// 社保键的保存复用工资规则的用例：坏值（比例超出 0～1、上下限颠倒、档位认不出）按领域层的校验拒收，
/// 好值存得进、读得回。
#[test]
fn social_rule_keys_go_through_validate_rule() {
    let f = Fixture::new("rule");

    // 比例填 1.5：超出 0～1，拒
    let error = f
        .service
        .save_pay_rule(
            keys::RATE_PENSION,
            ym("2026-01"),
            r#"{"unit":"1.5","person":"0.08"}"#,
            "",
        )
        .expect_err("比例超出范围要被拒");
    let message = message_of(error);
    assert!(message.contains("比例"), "{message}");

    // 上下限颠倒：拒
    let error = f
        .service
        .save_pay_rule(
            keys::BASE_BOUNDS,
            ym("2026-01"),
            r#"{"upper":"100.00","lower":"500.00"}"#,
            "",
        )
        .expect_err("上限低于下限要被拒");
    let message = message_of(error);
    assert!(message.contains("上限"), "{message}");

    // v0.1.0 的"本单位公积金下限用哪一档"不再登记：存它被拒（库里旧的记录不动，见下一条用例）
    let error = f
        .service
        .save_pay_rule(keys::HPF_DISTRICT, ym("2026-01"), "class1", "")
        .expect_err("不再登记的键存不进");
    let message = message_of(error);
    assert!(message.contains(keys::HPF_DISTRICT), "{message}");
    // 公积金上下限按旧版的三档存：读得出来，但不再收新存的
    let error = f
        .service
        .save_pay_rule(
            keys::HPF_BOUNDS,
            ym("2026-01"),
            r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#,
            "",
        )
        .expect_err("旧版的三档存法不再收");
    let message = message_of(error);
    assert!(message.contains("只存上限和本单位的一个下限"), "{message}");

    // 好值存得进：费率、上下限、大病、公积金上下限各一版
    f.service
        .save_pay_rule(
            keys::RATE_PENSION,
            ym("2026-01"),
            r#"{"unit":"0.16","person":"0.08"}"#,
            "",
        )
        .expect("存费率");
    f.service
        .save_pay_rule(
            keys::BASE_BOUNDS,
            ym("2026-01"),
            r#"{"upper":"22017.00","lower":"4403.00"}"#,
            "",
        )
        .expect("存上下限");
    f.service
        .save_pay_rule(
            keys::HPF_BOUNDS,
            ym("2026-01"),
            r#"{"upper":"32543.00","lower":"2120.00"}"#,
            "",
        )
        .expect("存公积金上下限（本单位在二类区，只存这一个下限）");
    f.service
        .save_pay_rule(
            keys::CRITICAL_ILLNESS,
            ym("2026-01"),
            r#"{"unit":"37.70","person":"1.00"}"#,
            "",
        )
        .expect("存大病固定加项");

    // 读得回：缴费参数页的清单里，现行版本就是刚存的；清单里没有档位那一键
    let views = f.service.pay_rules().expect("读参数清单");
    let view_of = |key: &str| {
        views
            .iter()
            .find(|view| view.key == key)
            .unwrap_or_else(|| panic!("清单里应当有 {key}"))
    };
    assert_eq!(
        view_of(keys::RATE_PENSION)
            .current
            .as_ref()
            .map(|rule| rule.value_text.as_str()),
        Some(r#"{"unit":"0.16","person":"0.08"}"#)
    );
    assert_eq!(
        view_of(keys::BASE_BOUNDS)
            .current
            .as_ref()
            .map(|rule| rule.value_text.as_str()),
        Some(r#"{"upper":"22017.00","lower":"4403.00"}"#)
    );
    assert_eq!(
        view_of(keys::HPF_BOUNDS)
            .current
            .as_ref()
            .map(|rule| rule.value_text.as_str()),
        Some(r#"{"upper":"32543.00","lower":"2120.00"}"#)
    );
    assert!(!view_of(keys::HPF_BOUNDS).current_is_legacy);
    assert!(
        !views.iter().any(|view| view.key == keys::HPF_DISTRICT),
        "「本单位公积金下限用哪一档」不再登记，清单里没有它"
    );
    // 同键同月再存是覆盖那一版，不是另存一版（现成用例的行为，社保键照旧）
    f.service
        .save_pay_rule(
            keys::CRITICAL_ILLNESS,
            ym("2026-01"),
            r#"{"unit":"0","person":"0"}"#,
            "改成 0",
        )
        .expect("覆盖那一版");
    // 重新读一遍：刚才那份清单是覆盖之前取的
    let views = f.service.pay_rules().expect("重新读参数清单");
    let view = views
        .iter()
        .find(|view| view.key == keys::CRITICAL_ILLNESS)
        .expect("清单里应当有这一键");
    assert_eq!(view.versions.len(), 1, "同键同月只有一版");
    assert_eq!(
        view.current.as_ref().map(|rule| rule.value_text.as_str()),
        Some(r#"{"unit":"0","person":"0"}"#)
    );
}

/// v0.1.0 留下的库：公积金上下限按三个档位存，另有两版"本单位用哪一档"的记录（1 月起一类区、10 月起二类区）。
/// 升级之后不改库：参数清单给界面的是按档位定下来的那一个下限——现行的那一版按今天所在的月份定（二类区），
/// 其余各版按自己生效的那个月定；库里的记录原样不动。再存一版现行存法的只是另存，旧记录还在。
#[test]
fn legacy_hpf_tiers_are_shown_as_one_lower_bound_without_touching_the_library() {
    let f = Fixture::new("legacy_tiers");
    let legacy = r#"{"upper":"32543.00","lower":"2270.00","lower_class2":"2120.00","lower_class3":"1970.00"}"#;
    let early = f.rule(keys::HPF_BOUNDS, "2025-01", legacy);
    f.rule(keys::HPF_BOUNDS, "2026-09", legacy);
    f.rule(keys::HPF_DISTRICT, "2025-01", "class1");
    f.rule(keys::HPF_DISTRICT, "2026-10", "class2");

    let view = f
        .service
        .pay_rules()
        .expect("读参数清单")
        .into_iter()
        .find(|view| view.key == keys::HPF_BOUNDS)
        .expect("清单里应当有公积金上下限");
    // 今天用到的是 2026-09 那一版 + 10 月起的二类区（用例在 2026-10 之后的任何一天跑都成立）
    let current = view.current.as_ref().expect("有现行的一版");
    assert_eq!(current.effective_from, ym("2026-09"));
    assert_eq!(
        current.value_text, r#"{"upper":"32543.00","lower":"2120.00"}"#,
        "现行的那一版按今天的月份定：二类区的下限"
    );
    assert!(view.current_is_legacy, "库里那一版还是旧版的存法");
    // 历史里的旧版（2025-01 起）按它生效那个月定：一类区
    let shown = |from: &str| {
        view.versions
            .iter()
            .find(|rule| rule.effective_from == ym(from))
            .unwrap_or_else(|| panic!("清单里应当有自 {from} 起的一版"))
            .value_text
            .clone()
    };
    assert_eq!(
        shown("2025-01"),
        r#"{"upper":"32543.00","lower":"2270.00"}"#
    );
    assert_eq!(
        shown("2026-09"),
        r#"{"upper":"32543.00","lower":"2120.00"}"#
    );
    // 档位那一键不在清单里；库里的四条记录（含档位的两条）原样不动
    let views = f.service.pay_rules().expect("读参数清单");
    assert!(!views.iter().any(|view| view.key == keys::HPF_DISTRICT));
    let stored = f.raw(|conn| {
        repo::pay::pay_rules(conn)
            .expect("读参数表")
            .into_iter()
            .filter(|rule| rule.rule_key == keys::HPF_DISTRICT || rule.id == early)
            .map(|rule| (rule.rule_key, rule.value_text))
            .collect::<Vec<(String, String)>>()
    });
    assert_eq!(stored.len(), 3, "两条档位记录和最早那一版上下限都还在");
    assert!(
        stored
            .iter()
            .any(|(key, value)| key == keys::HPF_DISTRICT && value == "class2"),
        "{stored:?}"
    );
    assert!(
        stored
            .iter()
            .any(|(key, value)| key == keys::HPF_BOUNDS && value == legacy),
        "库里那一版没被改写：{stored:?}"
    );

    // 像编辑器那样从本月另存一版（上限 + 一个下限）：只是多了一版，旧记录还在
    f.service
        .save_pay_rule(
            keys::HPF_BOUNDS,
            ym("2026-12"),
            r#"{"upper":"32543.00","lower":"2120.00"}"#,
            "按二类区重新保存",
        )
        .expect("另存一版");
    let views = f.service.pay_rules().expect("重新读参数清单");
    let view = views
        .iter()
        .find(|view| view.key == keys::HPF_BOUNDS)
        .expect("清单里应当有公积金上下限");
    assert_eq!(view.versions.len(), 3, "另存是加一版，不是改旧的那一版");
    assert!(!view.current_is_legacy, "现行的是新存的那一版");
    let still_there = f.raw(|conn| {
        repo::pay::pay_rules(conn)
            .expect("读参数表")
            .into_iter()
            .filter(|rule| rule.id == early)
            .map(|rule| rule.value_text)
            .collect::<Vec<String>>()
    });
    assert_eq!(still_there, vec![legacy.to_string()]);
}

// ---------- 启用自动计算 ----------

/// 没启用的库照旧能往 K～P 录手工数；启用把编辑中月份里这五项的手工数转成覆盖值（显示的数不变）、
/// 已封账月份不动；状态和日志记下来；重复启用被拒；启用后 `set_entries` 拒收这五项；
/// 重算时没录参保的人进"算不出来"：启用之后五个项目是公式项，领域层规定没登记某个险种的参保信息就算不出来
/// （漏扣比多扣难查），所以启用之前要先录参保——启用确认框说明的三件事之一。
#[test]
fn enable_social_auto_converts_manual_cells_and_marks_status() {
    let f = Fixture::new("enable");
    let jia = f.employee("T0001", "测试甲");
    f.seed_rules("2026-01");
    f.standard(jia, "2026-01", "180,000.00");

    // 编辑中的月份：名单里计发，往 K 列手工录 2,000.00——没启用的库照旧能录
    let open = f.open_month("2027-01");
    let member = f.member(open.id, jia, true);
    f.service
        .set_entries(
            pay_month("2027-01"),
            &[EntryChange {
                employee: jia,
                item_code: pay_item::SOCIAL_PENSION.to_string(),
                amount_text: Some("2,000.00".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("没启用的库照旧能往 K 列录手工数");
    assert_eq!(
        f.cell(member, pay_item::SOCIAL_PENSION),
        Some((Some(yuan("2,000.00")), None, EntryOrigin::Manual))
    );

    // 已封账的月份：K 列也有一个手工数 1,000.00（启用之后它必须一格不动）
    let closed = f.open_month("2026-12");
    let closed_member = f.member(closed.id, jia, true);
    f.put_cell(
        closed_member,
        pay_item::SOCIAL_PENSION,
        Some(yuan("1,000.00")),
        EntryOrigin::Manual,
    );
    f.close_month("2026-12");

    // 启用前状态：没启用
    let status = f.service.social_auto_status().expect("读启用状态");
    assert!(!status.enabled);
    assert_eq!(status.enabled_at, None);

    // 启用：一格转成覆盖值（编辑中的那个月）、重算了一个月、一个人进了"算不出来"
    let report = f.service.enable_social_auto().expect("启用");
    assert_eq!(report.overridden_cells, 1, "只有编辑中月份的手工格转覆盖");
    assert_eq!(report.recalculated_months, 1);
    assert_eq!(
        report.problem_employees, 1,
        "这个人一个险种都没登记，启用后算不出来（录了参保和基数的人就算得出来）"
    );

    // 编辑中月份：金额不变、来源改成"改过的"、系统数是空（这一行算不出来，系统数还没有）
    assert_eq!(
        f.cell(member, pay_item::SOCIAL_PENSION),
        Some((Some(yuan("2,000.00")), None, EntryOrigin::Override)),
        "手工数转成覆盖值，显示的数不变"
    );
    // 已封账月份一格不动
    assert_eq!(
        f.cell(closed_member, pay_item::SOCIAL_PENSION),
        Some((Some(yuan("1,000.00")), None, EntryOrigin::Manual)),
        "已封账月份不动"
    );

    // 状态：启用了，日志里有时间和操作人
    let status = f.service.social_auto_status().expect("读启用状态");
    assert!(status.enabled);
    assert_eq!(status.enabled_by, Some(BY.to_string()));
    assert!(status.enabled_at.is_some(), "启用时间从操作日志里取");

    // 重复启用被拒（只做单向）
    let message = message_of(f.service.enable_social_auto().expect_err("重复启用"));
    assert!(message.contains("已经启用"), "{message}");

    // 启用之后：`set_entries` 拒收这五项（计算格不能直接键入；问题按格报回）。
    // 拒收的话是 S4 给五个社保槽的专门说法——指路"改为手工数"，不再用一般公式项的那句
    let error = f
        .service
        .set_entries(
            pay_month("2027-01"),
            &[EntryChange {
                employee: jia,
                item_code: pay_item::SOCIAL_PENSION.to_string(),
                amount_text: Some("3,000.00".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect_err("计算格不能直接改");
    let issues = issues_of(error);
    assert!(
        issues.iter().any(|issue| {
            issue.message.contains("计算列") && issue.message.contains("改为手工数")
        }),
        "{issues:?}"
    );

    // 日志：modify + pay_item，摘要说明做了什么、覆盖的原因，不写金额（2000 / 2,000 不出现）
    let entries = f.audit_entries();
    let enable_logs = entries
        .iter()
        .filter(|entry| {
            entry.entity_type == codes::entity::PAY_ITEM
                && entry.summary.contains("启用社保公积金自动计算")
        })
        .collect::<Vec<_>>();
    assert_eq!(enable_logs.len(), 1, "启用只记一条日志");
    let summary = &enable_logs[0].summary;
    assert!(
        summary.contains("五个项目改为按基数和比例计算"),
        "{summary}"
    );
    assert!(summary.contains("1 格手工数转为覆盖值"), "{summary}");
    assert!(summary.contains("启用自动计算之前手工填的数"), "{summary}");
    assert!(
        !summary.contains("2000") && !summary.contains("2,000"),
        "{summary}"
    );
}
