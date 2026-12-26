//! S6 配套用例的验收：批量登记参保的"先看后写"（`preview_enroll_batch` / `enroll_batch`，
//! 做法照批量调整缴费基数）。
//!
//! 预览与写入一致、预览之后数据变了写入被拒、已登记的跳过并写明原因、一个人都加不进去被拒、
//! 日志一条且不写金额、作废只打标记不删行。数据全部编造（人名、工号、身份证号用不存在的地址码），
//! 每个测试用自己的临时目录，测完清理。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::view::{EnrollBatchAction, EnrollBatchPlan, EnrollBatchRow};
use hr_app::{AppError, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::pay_model::{
    EnrollStatus, PayPeriod, PayPeriodId, PeriodStatus, SocialEnrollment, SocialEnrollmentId,
    SocialKind, TaxPeriod,
};
use hr_storage::repo;
use rusqlite::Connection;

/// 服务层的操作人（日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

fn ym(text: &str) -> YearMonth {
    YearMonth::parse(text).expect("测试年月有效")
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

fn pay_month(text: &str) -> hr_domain::pay_model::PayMonth {
    hr_domain::pay_model::PayMonth::parse(text).expect("测试工资月份有效")
}

/// 用例被拒时给使用者看的那句话。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        AppError::Domain(error) => error.message,
        other => panic!("应当是给使用者看的一句话，实际是 {other:?}"),
    }
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_social_batch_{tag}_{}",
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
// 字段按这个顺序声明：服务（连同它打开的连接）先释放，临时目录才删得掉（Windows 上文件被占用着删不了）。
struct Fixture {
    service: Arc<HrService>,
    _dir: TempDir,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self { service, _dir: dir }
    }

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对；用完就关掉。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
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

    /// 经服务层登记一段参保信息（事先造数据用）。
    fn enroll(
        &self,
        employee: EmployeeId,
        kind: SocialKind,
        status: EnrollStatus,
        from: &str,
        to: Option<&str>,
    ) {
        let mut segment = SocialEnrollment {
            id: SocialEnrollmentId(0),
            employee_id: employee,
            kind,
            status,
            start_month: ym(from),
            end_month: to.map(ym),
            note: String::new(),
            voided: false,
        };
        self.service
            .save_enrollment(&mut segment)
            .expect("登记参保信息");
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

    /// 某人参保信息的"形状"：(起始月, 截止月, 状态, 作废)。
    fn shapes(
        &self,
        employee: EmployeeId,
    ) -> Vec<(YearMonth, Option<YearMonth>, EnrollStatus, bool)> {
        self.enrollment_rows(employee)
            .into_iter()
            .map(|row| (row.start_month, row.end_month, row.status, row.voided))
            .collect()
    }

    /// 操作日志的全部条目（新的在前）。
    fn audit_entries(&self) -> Vec<AuditEntry> {
        self.raw(|conn| repo::system::audit_log(conn, None, 200).expect("读操作日志"))
    }

    /// 一个还没保存的批量登记计划：给 `employees` 登记成 `status`、自 `from` 起。`note` 默认空。
    fn plan(
        &self,
        employees: Vec<EmployeeId>,
        kinds: Vec<SocialKind>,
        status: EnrollStatus,
        from: &str,
    ) -> EnrollBatchPlan {
        EnrollBatchPlan {
            employees,
            kinds,
            status,
            start_month: ym(from),
            note: String::new(),
            expected: Vec::new(),
        }
    }
}

/// 把预览的行原样带回计划（写入前必须走这一步）。
fn with_expected(plan: &EnrollBatchPlan, rows: &[EnrollBatchRow]) -> EnrollBatchPlan {
    EnrollBatchPlan {
        expected: rows.to_vec(),
        ..plan.clone()
    }
}

// ---------- 主用例：预览与写入一致、跳过写明原因、日志、作废不删行 ----------

/// 三个人三种情形：没段的直接新增、已有覆盖段的跳过、旧段截止在新段之前的接段。
/// 预览和写入一致；日志一条、不写金额；作废只打标记不删行。
#[test]
fn enroll_batch_preview_matches_write_and_skips_registered() {
    let f = Fixture::new("main");
    let jia = f.employee("T0001", "测试甲");
    let yi = f.employee("T0002", "测试乙");
    let bing = f.employee("T0003", "测试丙");
    // 乙：自 2027-01 起本单位缴、一直有效——覆盖计划起始月，跳过
    f.enroll(yi, SocialKind::Pension, EnrollStatus::Own, "2027-01", None);
    // 丙：自 2027-01 起至 2027-03 止——新段接在后面，新增
    f.enroll(
        bing,
        SocialKind::Pension,
        EnrollStatus::Own,
        "2027-01",
        Some("2027-03"),
    );

    let kinds = vec![SocialKind::Pension, SocialKind::Medical];
    let plan = f.plan(vec![jia, yi, bing], kinds, EnrollStatus::Own, "2027-04");

    // 预览：六行（3 人 × 2 险种）；甲、丙的养老是新增，乙的养老跳过，医疗三人都新增
    let preview = f.service.preview_enroll_batch(&plan).expect("预览");
    assert_eq!(preview.rows.len(), 6);
    assert_eq!(preview.added, 5, "乙的养老跳过，其余五段新增");
    assert_eq!(preview.skipped, 1);
    assert_eq!(preview.employees, 3);
    let row_of = |employee: EmployeeId, kind: SocialKind| {
        preview
            .rows
            .iter()
            .find(|row| row.employee == employee && row.kind == kind)
            .unwrap_or_else(|| panic!("预览里没有这一行：{employee:?} {kind:?}"))
    };
    let jia_pension = row_of(jia, SocialKind::Pension);
    assert_eq!(jia_pension.action, EnrollBatchAction::Add);
    assert_eq!(jia_pension.existing, None, "甲没有段");
    assert_eq!(jia_pension.skip_reason, None);
    let yi_pension = row_of(yi, SocialKind::Pension);
    assert_eq!(yi_pension.action, EnrollBatchAction::Skip);
    assert!(
        yi_pension
            .skip_reason
            .as_deref()
            .is_some_and(|text| text.contains("已登记") && text.contains("2027-01")),
        "跳过的原因写明已登记：{:?}",
        yi_pension.skip_reason
    );
    assert_eq!(
        yi_pension
            .existing
            .as_ref()
            .map(|snapshot| (snapshot.start_month, snapshot.end_month)),
        Some((ym("2027-01"), None)),
        "现状快照是乙的现行段"
    );
    let bing_pension = row_of(bing, SocialKind::Pension);
    assert_eq!(bing_pension.action, EnrollBatchAction::Add);
    assert_eq!(
        bing_pension
            .existing
            .as_ref()
            .map(|snapshot| (snapshot.start_month, snapshot.end_month)),
        Some((ym("2027-01"), Some(ym("2027-03")))),
        "丙的最新段进现状快照"
    );
    assert_eq!(f.shapes(yi).len(), 1, "预览不写库");

    // 没预览就写入：被拒
    let message = message_of(f.service.enroll_batch(&plan).expect_err("没预览要被拒"));
    assert!(message.contains("预览"), "{message}");

    // 正常的先看后写：预览 → 带回 → 写入
    let preview = f.service.preview_enroll_batch(&plan).expect("重新预览");
    let report = f
        .service
        .enroll_batch(&with_expected(&plan, &preview.rows))
        .expect("写入");
    assert_eq!(report.added, 5);
    assert_eq!(report.skipped, 1);
    assert_eq!(report.employees, 3);
    assert_eq!(report.start_month, ym("2027-04"));

    // 写入与预览一致：甲两个险种各一段自 2027-04 一直有效；乙的养老没动、医疗新一段；
    // 丙的养老旧段不动、新段接上
    assert_eq!(
        f.shapes(jia),
        vec![
            (ym("2027-04"), None, EnrollStatus::Own, false),
            (ym("2027-04"), None, EnrollStatus::Own, false),
        ],
        "甲的养老和医疗各新增一段"
    );
    assert_eq!(
        f.shapes(yi),
        vec![
            (ym("2027-01"), None, EnrollStatus::Own, false),
            (ym("2027-04"), None, EnrollStatus::Own, false),
        ],
        "乙的养老是原来那段，医疗是新增的"
    );
    assert_eq!(
        f.shapes(bing),
        vec![
            (ym("2027-01"), Some(ym("2027-03")), EnrollStatus::Own, false),
            (ym("2027-04"), None, EnrollStatus::Own, false),
            (ym("2027-04"), None, EnrollStatus::Own, false),
        ],
        "丙的养老旧段截止在 2027-03、新段接上，医疗另有一段新的"
    );

    // 清单里能看到新登记的段（走 enrollments 用例核对一遍）
    let rows = f
        .service
        .enrollments(hr_app::pay::view::SocialFilter::new())
        .expect("读参保清单");
    assert_eq!(rows.len(), 7, "1 段（乙养老）+ 6 段新增");

    // 日志：一条 register + social_enrollment，写人数、险种数、状态和起始月，不写金额
    let entries = f.audit_entries();
    let logs: Vec<&AuditEntry> = entries
        .iter()
        .filter(|entry| entry.entity_type == codes::entity::SOCIAL_ENROLLMENT)
        .filter(|entry| entry.summary.contains("批量登记"))
        .collect();
    assert_eq!(
        logs.len(),
        1,
        "{:?}",
        entries
            .iter()
            .filter(|entry| entry.entity_type == codes::entity::SOCIAL_ENROLLMENT)
            .map(|entry| entry.summary.as_str())
            .collect::<Vec<_>>()
    );
    let summary = &logs[0].summary;
    assert!(summary.contains("3 人"), "{summary}");
    assert!(summary.contains("2 个险种"), "{summary}");
    assert!(summary.contains("本单位缴"), "{summary}");
    assert!(summary.contains("自 2027-04 起"), "{summary}");
    assert_eq!(logs[0].action, codes::audit::REGISTER);
    assert_eq!(logs[0].actor, BY);

    // 作废一段只打标记不删行；再作废被拒
    let first = f.enrollment_rows(jia)[0].id;
    f.service
        .void_enrollment(first, "批量登记登错了一个人（编造）")
        .expect("作废");
    let shapes = f.shapes(jia);
    assert_eq!(shapes.len(), 2, "行还在（不物理删除）");
    assert!(shapes[0].3, "标了 voided");
    let message = message_of(
        f.service
            .void_enrollment(first, "再作废")
            .expect_err("已经作废"),
    );
    assert!(message.contains("已经作废"), "{message}");
}

// ---------- 拒收：预览后数据变了、范围里有人不在册、险种没选、一个人都加不进去 ----------

/// 预览之后有人改了参保信息：带着预览的行去写入被拒；范围里有人不在册、险种没选被拒；
/// 全部行都跳过（一个人都加不进去）写入被拒。
#[test]
fn enroll_batch_rejects_when_changed_or_nothing_to_add() {
    let f = Fixture::new("reject");
    let jia = f.employee("T0001", "测试甲");
    let yi = f.employee("T0002", "测试乙");

    let kinds = vec![SocialKind::Pension];
    let plan = f.plan(vec![jia, yi], kinds, EnrollStatus::Own, "2027-04");

    // 预览之后、写入之前，乙名下多了一段：带着预览的行去写入，被拒
    let preview = f.service.preview_enroll_batch(&plan).expect("预览");
    assert_eq!(preview.added, 2);
    f.enroll(yi, SocialKind::Pension, EnrollStatus::Own, "2027-04", None);
    let message = message_of(
        f.service
            .enroll_batch(&with_expected(&plan, &preview.rows))
            .expect_err("预览之后数据变了要被拒"),
    );
    assert!(message.contains("重新预览"), "{message}");

    // 范围里有人不在册：预览被拒
    let ghost_plan = f.plan(
        vec![jia, EmployeeId(424242)],
        vec![SocialKind::Pension],
        EnrollStatus::Own,
        "2027-04",
    );
    let message = message_of(
        f.service
            .preview_enroll_batch(&ghost_plan)
            .expect_err("不在册要被拒"),
    );
    assert!(message.contains("不在册"), "{message}");

    // 险种没选：被拒
    let no_kind = f.plan(vec![jia], Vec::new(), EnrollStatus::Own, "2027-04");
    let message = message_of(
        f.service
            .preview_enroll_batch(&no_kind)
            .expect_err("险种没选要被拒"),
    );
    assert!(message.contains("险种"), "{message}");

    // 人员没选：被拒
    let no_people = f.plan(
        Vec::new(),
        vec![SocialKind::Pension],
        EnrollStatus::Own,
        "2027-04",
    );
    let message = message_of(
        f.service
            .preview_enroll_batch(&no_people)
            .expect_err("人员没选要被拒"),
    );
    assert!(message.contains("人员范围"), "{message}");

    // 一个人都加不进去（乙刚刚登记了、甲从范围里去掉）：写入被拒
    let all_skip = f.plan(
        vec![yi],
        vec![SocialKind::Pension],
        EnrollStatus::Own,
        "2027-05",
    );
    let preview = f.service.preview_enroll_batch(&all_skip).expect("预览");
    assert_eq!(preview.added, 0, "场景本身：全部行都跳过");
    let message = message_of(
        f.service
            .enroll_batch(&with_expected(&all_skip, &preview.rows))
            .expect_err("一个人都加不进去要被拒"),
    );
    assert!(message.contains("没有要新增"), "{message}");
    assert_eq!(f.shapes(yi).len(), 1, "写入被拒时什么都不写");
}

// ---------- 跳过的几种形状：覆盖、同月、更晚起始月 ----------

/// 同一个人同一个险种：起始月之前有段但已截止 → 新增；同月已有一段 → 跳过；库里有起始月更晚的段 → 跳过。
#[test]
fn enroll_batch_skip_variants() {
    let f = Fixture::new("variants");
    let jia = f.employee("T0001", "测试甲");
    // 三段摆好：2027-01~02（截止）、2027-05 起（更晚才开始的段）
    f.enroll(
        jia,
        SocialKind::Pension,
        EnrollStatus::Own,
        "2027-01",
        Some("2027-02"),
    );
    f.enroll(jia, SocialKind::Hpf, EnrollStatus::Own, "2027-04", None);

    // 计划起始月 2027-03：养老的最新段截止在 2027-02，接段新增
    let march = f.plan(
        vec![jia],
        vec![SocialKind::Pension],
        EnrollStatus::Own,
        "2027-03",
    );
    let preview = f.service.preview_enroll_batch(&march).expect("预览");
    assert_eq!(preview.added, 1, "截止段之后接新段：新增");
    let report = f
        .service
        .enroll_batch(&with_expected(&march, &preview.rows))
        .expect("写入");
    assert_eq!(report.added, 1);
    assert_eq!(
        f.shapes(jia)
            .into_iter()
            .filter(|(start, _, _, voided)| !voided && start == &ym("2027-03"))
            .count(),
        1,
        "新段自 2027-03 起"
    );

    // 计划起始月 2027-04：公积金同月已有一段 → 跳过
    let same = f.plan(
        vec![jia],
        vec![SocialKind::Hpf],
        EnrollStatus::OtherUnit,
        "2027-04",
    );
    let preview = f.service.preview_enroll_batch(&same).expect("预览");
    assert_eq!(preview.added, 0, "同月已有一段：跳过");
    assert!(
        preview.rows[0]
            .skip_reason
            .as_deref()
            .is_some_and(|text| text.contains("2027-04")),
        "{:?}",
        preview.rows[0].skip_reason
    );

    // 计划起始月 2027-02：公积金的最新段（2027-04 起）在起始月之后 → 跳过
    let later = f.plan(
        vec![jia],
        vec![SocialKind::Hpf],
        EnrollStatus::None,
        "2027-02",
    );
    let preview = f.service.preview_enroll_batch(&later).expect("预览");
    assert_eq!(preview.added, 0, "库里有更晚才开始的段：跳过");
    assert!(
        preview.rows[0]
            .skip_reason
            .as_deref()
            .is_some_and(|text| text.contains("2027-04")),
        "{:?}",
        preview.rows[0].skip_reason
    );
    assert_eq!(f.shapes(jia).len(), 3, "跳过的行不动库里的记录");

    // 登记到已封账月份的起始月不拦（参保是主数据，日期段可以落在已封账月份，二期方案 5.6）
    let month = f.open_month("2027-01");
    f.raw(|conn| {
        let mut period = repo::pay::pay_period(conn, month.id)
            .expect("取月份")
            .expect("月份在库");
        period.status = PeriodStatus::Closed;
        repo::pay::update_pay_period(conn, &period, AT, BY).expect("改成已封账");
    });
    let past = f.plan(
        vec![jia],
        vec![SocialKind::Medical],
        EnrollStatus::Own,
        "2027-01",
    );
    let preview = f.service.preview_enroll_batch(&past).expect("预览");
    assert_eq!(preview.added, 1, "起始月落在已封账月份不拦");
}

impl Fixture {
    /// 直接写一个工资月份（只要一个能挂记录的月份；本文件的用例不碰计算）。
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
}
