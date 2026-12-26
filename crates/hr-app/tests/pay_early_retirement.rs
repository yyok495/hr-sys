//! 办内退时自动生成薪酬标准（WP33，存储与服务分册 5.4）的服务层用例。
//!
//! 口径（默认口径问题 13 答复"内退由公司发"）：办内退用内退信息表的税前数生成一条"固定月金额"
//! 的薪酬标准（来源 `early_retirement`，生效月份是内退开始日期所在的月），这个人原来最晚的一段
//! 自动截止；之后调生活费只改薪酬标准，内退信息表上的两个金额不再参与计算。内退名册的两个金额
//! 分别取自现行薪酬标准和最近一期已封账工资表的快照。数据全部编造。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hr_app::sample::sample_id_number;
use hr_app::{AppError, EmployeeFilter, ImportPlan, OnExisting, StatusExtra};
use hr_domain::civil::Date;
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{
    Department, Employee, EmployeeId, EmployeeInput, ItemStatus, RecordId, RosterKind as Kind,
    Unit, UnitId,
};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::{
    PayMethod, PayMonth, PayPeriod, PayPeriodId, PaySnapshot, PeriodStatus, SalaryStandard,
    SalaryStandardId, SnapshotId, StandardSource, TaxPeriod,
};
use hr_domain::payroll_run::PayLineResult;
use hr_domain::roster::RosterCell as Cell;
use hr_storage::repo;
use rust_xlsxwriter::{Format, Workbook};

use hr_app::HrService;

/// 测试里所有写入用同一个固定的时间（快照、日志的摘要不看时间，这里只图稳定）。
const AT: &str = "2027-01-05 09:00:00";
const BY: &str = "测试用户";

/// 以元为单位的金额换成整数"分"（`3,000.00` → 300000）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn day(text: &str) -> Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// 一笔内退的状态变动（税前必填，税后可以不填；两个数都是编造的）。
fn early_retire(before: i64, after: Option<i64>) -> StatusExtra {
    StatusExtra::EarlyRetire {
        allowance_before_tax_cents: Some(before),
        allowance_after_tax_cents: after,
    }
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_early_retirement_{tag}_{}",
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

/// 一个打开着的服务和它的数据目录。写用例走服务层，摆底层数据（快照）走另一条直连。
struct Fixture {
    service: std::sync::Arc<HrService>,
    _dir: TempDir,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let (service, _) = HrService::open(dir.path(), BY).expect("打开数据文件");
        Self { service, _dir: dir }
    }

    /// 另开一条到同一个数据文件的连接，摆测试数据或读库核对；用完就关。
    fn raw<T>(&self, work: impl FnOnce(&rusqlite::Connection) -> T) -> T {
        let conn = rusqlite::Connection::open(self.service.database_path()).expect("直连数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 测试用的部门：第一次调用时建，之后的人都挂在它下面（同一个名册排序才稳定）。
    fn department(&self) -> hr_domain::model::DepartmentId {
        let existing = self.service.departments().expect("部门列表");
        if let Some(found) = existing
            .iter()
            .find(|department| department.name == "测试部（编造）")
        {
            return found.id;
        }
        let mut unit = Unit {
            id: UnitId(0),
            code: "TST".to_string(),
            name: "测试单位（编造）".to_string(),
            short_name: "测试".to_string(),
            sort_order: 0,
            status: ItemStatus::Active,
        };
        self.service.save_unit(&mut unit).expect("建单位");
        let mut department = Department {
            id: hr_domain::model::DepartmentId(0),
            unit_id: unit.id,
            parent_id: None,
            code: "TST01".to_string(),
            name: "测试部（编造）".to_string(),
            sort_order: 0,
            status: ItemStatus::Active,
        };
        self.service
            .save_department(&mut department)
            .expect("建部门");
        department.id
    }

    /// 登记一名编造的在岗员工（工号 E 开头加数字，和示例工号同一个样子）。
    fn employee(&self, employee_no: &str, name: &str, tail: u32) -> EmployeeId {
        let category = self
            .service
            .dict_options(codes::dict::PERSON_CATEGORY)
            .expect("人员类别")
            .into_iter()
            .next()
            .expect("字典里至少有一个启用的人员类别")
            .0;
        let entry = day("2020-01-06");
        let mut employee = Employee::new(EmployeeInput {
            employee_no: employee_no.to_string(),
            name: name.to_string(),
            id_number: sample_id_number("1990-01-01", "male", tail),
            company_entry_date: Some(entry),
            first_entry_date: Some(entry),
            department_id: Some(self.department()),
            category_code: Some(category),
            employment_status: codes::status::ON_DUTY.to_string(),
            address: "某市某区示例路 1 号".to_string(),
            emergency_contact_name: "李某某".to_string(),
            emergency_contact_relationship: Some("spouse".to_string()),
            emergency_contact_phone: format!("138{:08}", tail),
            ..EmployeeInput::default()
        });
        self.service.save_employee(&mut employee).expect("登记员工");
        employee.id
    }

    /// 登记一段从 `from` 起、一直有效的薪酬标准。
    fn standard(&self, employee: EmployeeId, method: PayMethod, from: &str, amount: &str) {
        let mut standard = SalaryStandard {
            id: SalaryStandardId(0),
            employee_id: employee,
            method,
            effective_from: YearMonth::parse(from).expect("测试月份有效"),
            effective_to: None,
            amount_cents: yuan(amount),
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        };
        self.service
            .save_salary_standard(&mut standard)
            .expect("登记薪酬标准");
    }

    /// 办一次内退（税前数是编造的），返回这次变动的履历编号（撤销用）。
    fn retire(&self, employee: EmployeeId, effective: &str, before: i64) -> RecordId {
        self.service
            .apply_status_change(
                employee,
                codes::status::EARLY_RETIRED,
                None,
                day(effective),
                "测试：编造的内退",
                early_retire(before, None),
            )
            .expect("办内退")
            .id
    }

    /// 这个人的各段薪酬标准（含作废的，按生效月份排）。
    fn segments(&self, employee: EmployeeId) -> Vec<SalaryStandard> {
        self.service
            .salary_standards(Some(employee))
            .expect("薪酬标准")
            .into_iter()
            .map(|row| row.standard)
            .collect()
    }

    /// 某类操作日志的摘要（按动作和对象类型过滤，先来的在前）。
    fn audit(&self, action: &str, entity_type: &str) -> Vec<String> {
        self.service
            .audit_log(None, 1000)
            .expect("读操作日志")
            .into_iter()
            .filter(|entry| entry.action == action && entry.entity_type == entity_type)
            .map(|entry| entry.summary)
            .collect()
    }
}

// ---------- 办内退：自动生成薪酬标准 ----------

/// 办内退时用税前数生成一条"固定月金额"的薪酬标准（来源 early_retirement），
/// 前一段自动截止到它的上一个月；内退信息表上的两个金额照旧登记；日志写明生成。
#[test]
fn applying_early_retirement_generates_the_standard_and_cuts_the_previous_one() {
    let f = Fixture::new("generate");
    let jia = f.employee("E30990001", "测试甲", 1);
    f.standard(jia, PayMethod::Annual, "2026-01", "150,000.00");

    f.service
        .apply_status_change(
            jia,
            codes::status::EARLY_RETIRED,
            None,
            day("2026-06-01"),
            "测试：编造的内退",
            early_retire(yuan("3,000.00"), Some(yuan("2,800.00"))),
        )
        .expect("办内退");

    // 生成的一段：固定月金额、税前数、来源 early_retirement、自内退的月份起一直有效
    let segments = f.segments(jia);
    assert_eq!(segments.len(), 2, "原有的一段加生成的一段");
    let generated = segments
        .iter()
        .find(|standard| standard.source == StandardSource::EarlyRetirement)
        .expect("有一段来源是办内退时生成");
    assert_eq!(generated.method, PayMethod::Monthly);
    assert_eq!(
        generated.effective_from,
        YearMonth::parse("2026-06").unwrap()
    );
    assert_eq!(generated.effective_to, None);
    assert_eq!(generated.amount_cents, yuan("3,000.00"));
    assert_eq!(generated.note, "办内退时由内退信息表的税前数生成");
    // 原来那段被截止到生成月份的上一个月
    let previous = segments
        .iter()
        .find(|standard| standard.source == StandardSource::Manual)
        .expect("原来的一段还在");
    assert_eq!(
        previous.effective_to.map(|month| month.display()),
        Some("2026-05".to_string()),
        "前一段自动截止"
    );

    // 内退信息表上的两个金额照旧登记（只是不再参与计算）
    let detail = f
        .service
        .employee_detail(jia)
        .expect("读详情")
        .expect("档案在");
    let early = detail.early_retirement.expect("内退信息");
    assert_eq!(early.allowance_before_tax_cents, Some(yuan("3,000.00")));
    assert_eq!(early.allowance_after_tax_cents, Some(yuan("2,800.00")));

    // 日志：状态变动带"已生成"；薪酬标准的登记日志不写金额
    let change_log = f.audit(codes::audit::STATUS_CHANGE, "employee");
    assert!(
        change_log
            .iter()
            .any(|summary| summary.ends_with("；已生成自 2026-06 起的薪酬标准")),
        "{change_log:?}"
    );
    let standard_log = f.audit(codes::audit::REGISTER, codes::entity::SALARY_STANDARD);
    assert_eq!(
        standard_log.len(),
        2,
        "手工登记一段 + 办内退生成一段：{standard_log:?}"
    );
    assert!(
        standard_log
            .iter()
            .any(|summary| summary == "办内退时生成 测试甲（E30990001）的薪酬标准：自 2026-06 起按固定月金额，原来的一段截止到 2026-05"),
        "{standard_log:?}"
    );
}

/// 税前生活费必填（系统按它生成薪酬标准），两个金额都仍不能为负；被拒时什么都不写。
#[test]
fn early_retirement_without_the_before_tax_amount_is_rejected() {
    let f = Fixture::new("required");
    let jia = f.employee("E30990001", "测试甲", 1);

    let error = f
        .service
        .apply_status_change(
            jia,
            codes::status::EARLY_RETIRED,
            None,
            day("2026-06-01"),
            "测试：编造的内退",
            StatusExtra::EarlyRetire {
                allowance_before_tax_cents: None,
                allowance_after_tax_cents: Some(yuan("2,800.00")),
            },
        )
        .expect_err("税前不填应被拒");
    let AppError::Issues(issues) = error else {
        panic!("应当是按字段报的问题：{error:?}")
    };
    let problem = issues
        .errors
        .iter()
        .find(|error| error.field == Some("allowance_before_tax_cents"))
        .expect("问题挂在税前那一栏上");
    assert!(
        problem.message.contains("办内退要填税前生活费"),
        "{}",
        problem.message
    );

    // 负数同样被拒（两个金额都查不为负）
    let error = f
        .service
        .apply_status_change(
            jia,
            codes::status::EARLY_RETIRED,
            None,
            day("2026-06-01"),
            "测试：编造的内退",
            early_retire(-1, None),
        )
        .expect_err("负数应被拒");
    let AppError::Issues(issues) = error else {
        panic!("应当是按字段报的问题：{error:?}")
    };
    assert!(
        issues
            .errors
            .iter()
            .any(|error| error.message.contains("不能是负数")),
        "{:?}",
        issues.errors
    );

    // 两次被拒：状态没变、没有内退记录、没有薪酬标准、没有这次变动的日志
    let detail = f
        .service
        .employee_detail(jia)
        .expect("读详情")
        .expect("档案在");
    assert_eq!(detail.row.status_code, codes::status::ON_DUTY);
    assert!(detail.early_retirement.is_none());
    assert!(f.segments(jia).is_empty());
    assert!(
        f.audit(codes::audit::STATUS_CHANGE, "employee").is_empty(),
        "被拒时不记日志"
    );
}

/// 撤销内退变动：生成的那段薪酬标准一并作废（原因"撤销内退变动"）；被它截止掉的前一段
/// 在"生成的就是最晚一段"时恢复成一直有效，后面还有别的段时不动并在撤销日志里提醒。
#[test]
fn undoing_the_change_voids_the_generated_standard_and_restores_or_keeps_the_previous_one() {
    let f = Fixture::new("undo");
    let jia = f.employee("E30990001", "测试甲", 1);
    f.standard(jia, PayMethod::Annual, "2026-01", "150,000.00");
    let change = f.retire(jia, "2026-06-01", yuan("3,000.00"));

    f.service
        .undo_change(change, "测试：编造的撤销")
        .expect("撤销内退变动");

    // 生成的那段作废了（只作标记，记录还在）；前一段恢复成一直有效
    let segments = f.segments(jia);
    let generated = segments
        .iter()
        .find(|standard| standard.source == StandardSource::EarlyRetirement)
        .expect("生成的那段还在库里（已作废）");
    assert!(generated.voided, "生成的那段应已作废");
    let previous = segments
        .iter()
        .find(|standard| standard.source == StandardSource::Manual)
        .expect("前一段还在");
    assert_eq!(previous.effective_to, None, "前一段恢复成一直有效");

    // 日志：作废薪酬标准写明原因；撤销日志不提醒（前一段已经恢复了）
    let void_log = f.audit(codes::audit::VOID, codes::entity::SALARY_STANDARD);
    assert!(
        void_log
            .iter()
            .any(|summary| summary.contains("撤销内退变动")),
        "{void_log:?}"
    );
    let undo_log = f.audit(codes::audit::UNDO_CHANGE, "employment_change");
    assert!(
        undo_log
            .iter()
            .all(|summary| !summary.contains("原薪酬标准仍截止在")),
        "前一段恢复了，不需要提醒：{undo_log:?}"
    );

    // 另一种情况：生成之后又有人工登记的更晚一段，撤销时前一段不恢复，撤销日志提醒去检查
    let f = Fixture::new("undo_keep");
    let jia = f.employee("E30990001", "测试甲", 1);
    f.standard(jia, PayMethod::Annual, "2026-01", "150,000.00");
    let change = f.retire(jia, "2026-06-01", yuan("3,000.00"));
    // 之后调过一次"生活费"（手工登记 2027-01 起，自动把生成的那段截止到 2026-12）
    f.standard(jia, PayMethod::Monthly, "2027-01", "3,500.00");

    f.service
        .undo_change(change, "测试：编造的撤销")
        .expect("撤销内退变动");

    let segments = f.segments(jia);
    let generated = segments
        .iter()
        .find(|standard| standard.source == StandardSource::EarlyRetirement)
        .expect("生成的那段在");
    assert!(generated.voided, "生成的那段应已作废");
    let previous = segments
        .iter()
        .find(|standard| {
            standard.source == StandardSource::Manual && standard.method == PayMethod::Annual
        })
        .expect("最早的一段在");
    assert_eq!(
        previous.effective_to.map(|month| month.display()),
        Some("2026-05".to_string()),
        "后面还有别的段，前一段不恢复"
    );
    let undo_log = f.audit(codes::audit::UNDO_CHANGE, "employment_change");
    assert!(
        undo_log
            .iter()
            .any(|summary| summary.contains("原薪酬标准仍截止在 2026-05，请到薪酬标准里检查")),
        "{undo_log:?}"
    );
}

// ---------- 补录（save_early_retirement）：新增生成、修改不碰 ----------

/// 补录内退信息：新增且税前数有值时同样生成薪酬标准；修改时不再碰它（两个金额是
/// "办内退时的标准"，调生活费去薪酬标准页）。
#[test]
fn recording_after_the_fact_generates_only_when_creating() {
    let f = Fixture::new("after_the_fact");
    let jia = f.employee("E30990001", "测试甲", 1);

    let mut record = hr_domain::model::EarlyRetirement {
        id: RecordId(0),
        employee_id: jia,
        start_date: day("2026-03-01"),
        allowance_before_tax_cents: Some(yuan("3,000.00")),
        allowance_after_tax_cents: None,
        voided: false,
    };
    f.service
        .save_early_retirement(&mut record)
        .expect("补录内退信息");
    let generated = f
        .segments(jia)
        .into_iter()
        .find(|standard| standard.source == StandardSource::EarlyRetirement)
        .expect("补录新增时生成了薪酬标准");
    assert_eq!(
        generated.effective_from,
        YearMonth::parse("2026-03").unwrap()
    );
    assert_eq!(generated.amount_cents, yuan("3,000.00"));
    let generated_id = generated.id;

    // 修改这条内退记录（金额改成别的数）：薪酬标准一动不动
    record.allowance_before_tax_cents = Some(yuan("4,000.00"));
    f.service
        .save_early_retirement(&mut record)
        .expect("修改内退信息");
    let standard = f
        .segments(jia)
        .into_iter()
        .find(|standard| standard.id == generated_id)
        .expect("那段还在");
    assert_eq!(
        (standard.amount_cents, standard.effective_from),
        (yuan("3,000.00"), YearMonth::parse("2026-03").unwrap()),
        "修改内退信息不碰薪酬标准"
    );

    // 新增但税前数没有：不生成
    let yi = f.employee("E30990002", "测试乙", 2);
    let mut record = hr_domain::model::EarlyRetirement {
        id: RecordId(0),
        employee_id: yi,
        start_date: day("2026-03-01"),
        allowance_before_tax_cents: None,
        allowance_after_tax_cents: Some(yuan("2,800.00")),
        voided: false,
    };
    f.service
        .save_early_retirement(&mut record)
        .expect("补录内退信息（没有税前数）");
    assert!(f.segments(yi).is_empty(), "没有税前数就不生成薪酬标准");
}

// ---------- 导入内退名册：生成薪酬标准、重叠的行报错 ----------

/// 造一份只有一个内退工作表的花名册（内退花名册没有身份证号一列，按姓名对上库里已有的人）。
fn early_roster_file(
    path: &Path,
    name: &str,
    start_date: &str,
    before: f64,
    after: f64,
) -> PathBuf {
    let mut book = Workbook::new();
    let plain = Format::new();
    let sheet = book.add_worksheet();
    sheet.set_name("内退").expect("工作表名");
    let headers = hr_domain::roster::columns(Kind::EarlyRetired, "进入上级体系时间");
    let col = |key: &str| {
        headers
            .iter()
            .position(|column| column.key == key)
            .expect("有这一列") as u16
    };
    sheet
        .merge_range(
            0,
            0,
            0,
            (headers.len() - 1) as u16,
            "某公司内退人员花名册（截止2027年1月31日）",
            &plain,
        )
        .expect("标题");
    for (index, column) in headers.iter().enumerate() {
        sheet
            .write_string(1, index as u16, &column.header)
            .expect("表头");
    }
    for (key, value) in [("name", name), ("start_date", start_date)] {
        sheet.write_string(2, col(key), value).expect("写一格");
    }
    sheet
        .write_number(2, col("allowance_before_tax"), before)
        .expect("写税前");
    sheet
        .write_number(2, col("allowance_after_tax"), after)
        .expect("写税后");
    book.save(path).expect("保存测试文件");
    path.to_path_buf()
}

/// 一份文件（一个内退工作表）的导入计划。
fn plan_of(service: &HrService, file: &Path, on_existing: OnExisting) -> ImportPlan {
    let scanned = HrService::scan_workbook(file).expect("扫描文件");
    assert_eq!(scanned.sheets.len(), 1);
    let sheets: Vec<_> = scanned
        .sheets
        .iter()
        .filter_map(|sheet| {
            let kind = sheet.suggested?;
            Some(service.plan_sheet(kind, sheet).expect("默认安排"))
        })
        .collect();
    assert_eq!(sheets.len(), 1, "内退表要能认出来");
    ImportPlan {
        path: file.to_path_buf(),
        sheets,
        add_missing: false,
        on_existing,
    }
}

/// 导入内退名册：写入阶段用税前数生成薪酬标准，内退信息表上的两个金额照旧；
/// "生成之后会重叠"的行在校验阶段就报错，导不进去。
#[test]
fn importing_an_early_retired_roster_generates_the_standard_and_rejects_overlaps() {
    let f = Fixture::new("import");
    // 先导一份完整的花名册：内退的测试己带着税前 3,200.50，写入时生成薪酬标准
    f.service
        .set_parameter("company.name", "示例公司", None, "")
        .expect("公司名称：库里一个单位都没有时，拿它建单位");
    let file = hr_app::sample::write_roster_workbook(&f._dir.path().join("花名册.xlsx"), false);
    let scanned = HrService::scan_workbook(&file).expect("扫描");
    let sheets: Vec<_> = scanned
        .sheets
        .iter()
        .filter_map(|sheet| {
            let kind = sheet.suggested?;
            Some(f.service.plan_sheet(kind, sheet).expect("默认安排"))
        })
        .collect();
    let plan = ImportPlan {
        path: file.clone(),
        sheets,
        add_missing: true,
        on_existing: OnExisting::Reject,
    };
    let preview = f.service.import_preview(&plan).expect("预览");
    assert_eq!(preview.error_rows, 0, "示例花名册没有错误行");
    f.service.import_apply(&plan).expect("导入");

    let ji = f
        .service
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .into_iter()
        .find(|row| row.name == "测试己")
        .expect("内退的示例行");
    let generated = f
        .segments(ji.id)
        .into_iter()
        .find(|standard| standard.source == StandardSource::EarlyRetirement)
        .expect("导入之后薪酬标准存在");
    assert_eq!(generated.method, PayMethod::Monthly);
    assert_eq!(
        generated.effective_from,
        YearMonth::parse("2023-06").unwrap()
    );
    assert_eq!(generated.amount_cents, 320_050);
    let detail = f
        .service
        .employee_detail(ji.id)
        .expect("读详情")
        .expect("档案在");
    let early = detail.early_retirement.expect("内退信息");
    assert_eq!(early.allowance_before_tax_cents, Some(320_050));
    assert_eq!(early.allowance_after_tax_cents, Some(280_000));

    // 重叠：给在岗的测试甲登记一段 2026-01 起、一直有效的薪酬标准，再导一行"2026-01 起内退"
    // ——生成会和他现有的段重叠，校验阶段就报错，导不进去
    let jia = f
        .service
        .employees(&EmployeeFilter::default())
        .expect("员工列表")
        .into_iter()
        .find(|row| row.name == "测试甲")
        .expect("在职的示例行");
    f.standard(jia.id, PayMethod::Annual, "2026-01", "150,000.00");
    let file = early_roster_file(
        &f._dir.path().join("重叠.xlsx"),
        "测试甲",
        "2026-01-01",
        3_200.0,
        2_800.0,
    );
    let plan = plan_of(&f.service, &file, OnExisting::Update);
    let preview = f.service.import_preview(&plan).expect("预览");
    assert_eq!(preview.error_rows, 1, "重叠的行要报错");
    let error = &preview.rows[0]
        .errors
        .iter()
        .find(|(field, _)| field == "allowance_before_tax")
        .expect("错误挂在税前金额那一列上")
        .1;
    assert!(error.contains("重叠"), "{error}");
    assert!(f.service.import_apply(&plan).is_err(), "有错误行时导不进去");

    // 内退时间改到现有段之后：衔接得上（现有段自动截止到 2026-05），导入成功并生成
    let file = early_roster_file(
        &f._dir.path().join("衔接.xlsx"),
        "测试甲",
        "2026-06-01",
        3_200.0,
        2_800.0,
    );
    let plan = plan_of(&f.service, &file, OnExisting::Update);
    let preview = f.service.import_preview(&plan).expect("预览");
    assert_eq!(preview.error_rows, 0, "衔接得上就不是错误");
    f.service.import_apply(&plan).expect("导入");
    let segments = f.segments(jia.id);
    let generated = segments
        .iter()
        .find(|standard| standard.source == StandardSource::EarlyRetirement)
        .expect("导入之后薪酬标准存在");
    assert_eq!(
        generated.effective_from,
        YearMonth::parse("2026-06").unwrap()
    );
    let previous = segments
        .iter()
        .find(|standard| standard.source == StandardSource::Manual)
        .expect("原来的一段在");
    assert_eq!(
        previous.effective_to.map(|month| month.display()),
        Some("2026-05".to_string()),
        "原来的段被截止到生成月份的上一个月"
    );
}

// ---------- 内退名册的两个金额：来自薪酬标准和最近一期已封账工资表 ----------

/// 摆一个月的工资月份和几个人的快照行（测试数据直接写库；已封账月份以快照为准，
/// 这正是 `latest_closed_net_in` 读的东西）。`lines` 是（员工，计不发，实发）。
/// 库里的触发器只许在"编辑中"写快照，所以先以编辑中写进去，再把月份置成要测的状态。
fn stage_pay_month(
    f: &Fixture,
    month: &str,
    status: PeriodStatus,
    lines: &[(EmployeeId, bool, Option<i64>)],
) {
    f.raw(|conn| {
        let mut period = PayPeriod {
            id: PayPeriodId(0),
            month: PayMonth::parse(month).expect("测试月份有效"),
            planned_pay_date: day("2027-01-15"),
            actual_pay_date: None,
            tax_period: TaxPeriod::parse(month).expect("测试税款所属期有效"),
            status: PeriodStatus::Open,
            void_reason: String::new(),
            voided_at: String::new(),
            voided_by: String::new(),
            calculated_at: Some(AT.to_string()),
            calculated_by: BY.to_string(),
            rule_versions_json: String::new(),
            closed_at: AT.to_string(),
            closed_by: BY.to_string(),
            close_note: String::new(),
        };
        repo::pay::insert_pay_period(conn, &mut period, AT, BY).expect("写工资月份");
        for &(employee, included, net) in lines {
            let line = PayLineResult {
                employee_id: employee,
                included,
                amounts: BTreeMap::new(),
                texts: BTreeMap::new(),
                overrides: Vec::new(),
                net_cents: net,
            };
            let mut snapshot = PaySnapshot {
                id: SnapshotId(0),
                period_id: period.id,
                employee_id: employee,
                document_json: "[]".to_string(),
                result_json: serde_json::to_string(&line).expect("结果行写成文本"),
                appendix_json: "[]".to_string(),
                taken_at: AT.to_string(),
                taken_by: BY.to_string(),
            };
            repo::pay::insert_pay_snapshot(conn, &mut snapshot).expect("写快照");
        }
        // 封账的摆成已封账（状态、封账时间；计划发放日期照封账的规矩定下来）
        if status != PeriodStatus::Open {
            let mut closed = repo::pay::pay_period(conn, period.id)
                .expect("读月份")
                .expect("月份在");
            closed.status = status;
            closed.planned_pay_date = day("2027-01-15");
            closed.closed_at = AT.to_string();
            closed.closed_by = BY.to_string();
            repo::pay::update_pay_period(conn, &closed, AT, BY).expect("把月份置成目标状态");
        }
    });
}

/// 内退名册的"税前金额"读现行薪酬标准、"税后金额"读最近一期已封账工资表里计发时的实发：
/// 没有快照的月份跳过、不计发的月份再往前找、编辑中的月份不算，都没有时两列留空。
#[test]
fn the_roster_amounts_come_from_the_standard_and_the_last_closed_payroll() {
    let f = Fixture::new("roster_amounts");
    let jia = f.employee("E30990001", "测试甲", 1);
    let yi = f.employee("E30990002", "测试乙", 2);
    f.retire(jia, "2026-01-10", yuan("3,000.00"));
    f.retire(yi, "2026-01-10", yuan("2,000.00"));

    // 2026-10 已封账：甲、乙都计发，实发各 2,900.00 / 2,900.00
    stage_pay_month(
        &f,
        "2026-10",
        PeriodStatus::Closed,
        &[
            (jia, true, Some(yuan("2,900.00"))),
            (yi, true, Some(yuan("2,900.00"))),
        ],
    );
    // 2026-11 已封账：甲计发、实发 2,850.00；乙在名单里但这个月不计发
    stage_pay_month(
        &f,
        "2026-11",
        PeriodStatus::Closed,
        &[(jia, true, Some(yuan("2,850.00"))), (yi, false, None)],
    );
    // 2026-12 编辑中：不算"最近一期已封账"
    stage_pay_month(
        &f,
        "2026-12",
        PeriodStatus::Open,
        &[(jia, true, Some(yuan("9,999.00")))],
    );

    // 截止 2026-11-30：甲的税后是 2026-11 的 2,850.00；乙往前找到 2026-10 的 2,900.00
    let roster = f
        .service
        .roster(Kind::EarlyRetired, day("2026-11-30"), true)
        .expect("内退名册");
    assert_eq!(roster.rows.len(), 2);
    let before = roster
        .columns
        .iter()
        .position(|column| column.key == "allowance_before_tax")
        .expect("有税前金额一列");
    let after = roster
        .columns
        .iter()
        .position(|column| column.key == "allowance_after_tax")
        .expect("有税后金额一列");
    let row_of = |roster: &hr_app::Roster, id: EmployeeId| -> Vec<Cell> {
        let index = roster
            .people
            .iter()
            .position(|found| *found == id)
            .expect("这个人在名册里");
        roster.rows[index].clone()
    };
    let jia_row = row_of(&roster, jia);
    assert_eq!(
        jia_row[before],
        Cell::Cents(yuan("3,000.00")),
        "税前来自薪酬标准"
    );
    assert_eq!(
        jia_row[after],
        Cell::Cents(yuan("2,850.00")),
        "税后来自最近一期已封账"
    );
    let yi_row = row_of(&roster, yi);
    assert_eq!(yi_row[before], Cell::Cents(yuan("2,000.00")));
    assert_eq!(
        yi_row[after],
        Cell::Cents(yuan("2,900.00")),
        "最近一期不计发（快照在但不计发）时，再往前找计发的那个月"
    );

    // 掩码导出时两列都是 ***
    let masked = f
        .service
        .roster(Kind::EarlyRetired, day("2026-11-30"), false)
        .expect("内退名册（掩码）");
    assert_eq!(masked.rows[0][before], Cell::text("***"));
    assert_eq!(masked.rows[0][after], Cell::text("***"));

    // 还没有任何已封账工资表的人（提前办了内退）：两列留空（尾号取奇数，身份证号才不撞）
    let bing = f.employee("E30990003", "测试丙", 5);
    f.retire(bing, "2026-02-01", yuan("2,500.00"));
    let roster = f
        .service
        .roster(Kind::EarlyRetired, day("2026-11-30"), true)
        .expect("内退名册");
    let bing_row = row_of(&roster, bing);
    assert_eq!(bing_row[before], Cell::Cents(yuan("2,500.00")));
    assert_eq!(bing_row[after], Cell::text(""));
}
