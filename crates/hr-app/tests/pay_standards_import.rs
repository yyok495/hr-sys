//! WP18 的验收：薪酬标准批量导入（`hr_app::pay::standards_import`）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例；员工档案和已有的薪酬标准用 `hr-storage` 的仓储函数
//! 直接写进同一个数据文件（编造的数据）。预览的四种计数、有错整批不写（备份也不做）、写入前的
//! `before-import-` 备份、新旧两段的衔接、日志、夹具函数写出的文件能被预览读回，各有一个用例。
//!
//! 人名、工号、身份证号、金额全部编造（"测试甲"……、不存在的地址码 `000000`）；金额期望值写成
//! `yuan("6,000.00")` 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。
//!
//! 提交进仓库的夹具 `tests/fixtures/pay_standards.xlsx` 用下面标了 `#[ignore]` 的生成用例造出来
//! （内容在 [`fixture_rows`]，读夹具的测试用的是同一份，两处不会走样）：
//! `cargo test -p hr-app --test pay_standards_import regenerate_fixture -- --ignored`

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hr_app::pay::standards_import::{StandardsImportRow, write_standards_workbook};
use hr_app::{AppError, HrService};
use hr_domain::dates::YearMonth;
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::{PayMethod, PayMonth, SalaryStandard, SalaryStandardId, StandardSource};
use hr_storage::repo;
use rusqlite::Connection;
use rust_xlsxwriter::Workbook;

/// 服务层的操作人（日志里记的名字）。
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

fn ym(text: &str) -> YearMonth {
    YearMonth::parse(text).expect("测试月份有效")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn day(text: &str) -> hr_domain::civil::Date {
    hr_domain::dates::parse_day(text, "date").expect("测试日期有效")
}

/// 用例被拒时给使用者看的那句话（服务层自己给的一句）。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        other => panic!("应当是一句话，实际是 {other:?}"),
    }
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_standards_import_{tag}_{}",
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

    /// 另开一个到同一个数据文件的连接，交给仓储函数写测试数据或读库核对；用完就关。
    fn raw<T>(&self, work: impl FnOnce(&Connection) -> T) -> T {
        let conn = Connection::open(self.service.database_path()).expect("直接打开数据文件");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("打开外键检查");
        work(&conn)
    }

    /// 测试的临时目录：导入文件写在这里。
    fn path(&self) -> &Path {
        self._dir.path()
    }

    /// 登记一个人：入职日期 2015-07-01，在岗，没有部门。身份证号用不存在的地址码，全部编造。
    fn employee_in(&self, employee_no: &str, name: &str) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: Some(day("2015-07-01")),
                first_entry_date: Some(day("2015-07-01")),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 按工号查一个人的编号。
    fn employee_id(&self, employee_no: &str) -> EmployeeId {
        self.raw(|conn| {
            repo::employee::employee_by_no(conn, employee_no)
                .expect("查员工")
                .expect("有这个工号")
                .id
        })
    }

    /// 直接往库里写一段薪酬标准（不走服务层，摆好"修改 / 跳过 / 重叠"之前的样子）；
    /// `to` 是截止月份，`None` 是一直有效；金额以元为单位给。
    fn standard_in(
        &self,
        employee: EmployeeId,
        method: PayMethod,
        from: &str,
        to: Option<&str>,
        amount: &str,
        note: &str,
    ) -> SalaryStandardId {
        let mut standard = SalaryStandard {
            id: SalaryStandardId(0),
            employee_id: employee,
            method,
            effective_from: ym(from),
            effective_to: to.map(ym),
            amount_cents: yuan(amount),
            source: StandardSource::Manual,
            note: note.to_string(),
            voided: false,
        };
        self.raw(|conn| {
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
        });
        standard.id
    }

    /// 某人库里的各段（含作废的）的"起、止、金额、是否作废"，按生效月份排列。
    fn shape_of(&self, employee: EmployeeId) -> Vec<(YearMonth, Option<YearMonth>, i64, bool)> {
        self.raw(|conn| {
            let mut segments =
                repo::pay::salary_standards(conn, Some(employee), true).expect("读薪酬标准");
            segments.sort_by(|left, right| {
                (left.effective_from, left.id).cmp(&(right.effective_from, right.id))
            });
            segments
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
        })
    }

    /// 库里薪酬标准的总条数（含作废的）：判断"导入有没有写进去"用。
    fn standard_count(&self) -> usize {
        self.raw(|conn| {
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM salary_standard", [], |row| row.get(0))
                .expect("数薪酬标准");
            count as usize
        })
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
}

// ---------- 导入文件 ----------

/// 提交进仓库的夹具的路径。
fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("pay_standards.xlsx")
}

/// 提交进仓库的夹具里有的行（全部编造）。生成夹具和读夹具的测试用同一份，两处不会走样。
/// 按文件里的顺序：新增、修改、跳过各一条，然后是六行各有一种问题（工号找不到、金额不是数字、
/// 金额是负数、发法认不出、生效月份认不出、插进两段中间造成重叠）。
fn fixture_rows() -> Vec<[String; 6]> {
    [
        // 新增：这个人还没有任何一段
        ["T0001", "测试甲", "年薪制", "150000.00", "2027-03", ""],
        // 修改：库里 2027-01 已有一段 6,000.00
        ["T0002", "测试乙", "固定月金额", "7000.00", "2027-01", ""],
        // 跳过：和库里 2027-01 那一段一模一样（金额 6,000.00、说明"原说明"）
        [
            "T0003",
            "测试丙",
            "固定月金额",
            "6000.00",
            "2027-01",
            "原说明",
        ],
        // 工号找不到
        ["T9999", "测试无", "固定月金额", "5000.00", "2027-03", ""],
        // 金额不是数字
        ["T0001", "测试甲", "固定月金额", "abc", "2027-04", ""],
        // 金额是负数
        ["T0001", "测试甲", "固定月金额", "-100", "2027-05", ""],
        // 发法认不出
        ["T0001", "测试甲", "日结", "6000", "2027-06", ""],
        // 生效月份认不出
        ["T0001", "测试甲", "固定月金额", "6000", "2027-13", ""],
        // 这个人的两段是 2026-01..2026-12 和 2027-03 起；2027-01 插在中间造成重叠
        ["T0004", "测试丁", "固定月金额", "6000", "2027-01", ""],
    ]
    .into_iter()
    .map(|row| row.map(String::from))
    .collect()
}

/// 用原始文字写一个导入文件（可以写故意写错的行）：第一张工作表、表头在第 1 行，
/// 列的顺序和 [`write_standards_workbook`] 一样。
fn write_raw_workbook(path: &Path, rows: &[[String; 6]]) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("薪酬标准").expect("工作表名");
    let headers = ["工号", "姓名", "发法", "金额（元）", "生效月份", "备注"];
    for (index, text) in headers.iter().enumerate() {
        sheet.write_string(0, index as u16, *text).expect("表头");
    }
    for (index, row) in rows.iter().enumerate() {
        let line = (index + 1) as u32;
        for (column, cell) in row.iter().enumerate() {
            sheet
                .write_string(line, column as u16, cell.as_str())
                .expect("写一格");
        }
    }
    book.save(path).expect("写文件");
}

/// 重新生成提交进仓库的夹具（`tests/fixtures/pay_standards.xlsx`）。平时不跑，要重新生成时手工运行：
/// `cargo test -p hr-app --test pay_standards_import regenerate_fixture -- --ignored`
#[test]
#[ignore = "只在要重新生成夹具时手工运行"]
fn regenerate_fixture_writes_the_committed_workbook() {
    let path = fixture_path();
    write_raw_workbook(&path, &fixture_rows());
    assert!(path.is_file(), "{}", path.display());
}

/// 预览测试和"有错不写"测试共同的数据库底子：甲（没有标准）、乙（2027-01 起 6,000.00）、
/// 丙（2027-01 起 6,000.00，说明"原说明"）、丁（2026-01..2026-12 和 2027-03 起两段）。
fn seed_for_preview(f: &Fixture) -> (EmployeeId, EmployeeId, EmployeeId, EmployeeId) {
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    f.standard_in(yi, PayMethod::Monthly, "2027-01", None, "6,000.00", "");
    let bing = f.employee_in("T0003", "测试丙");
    f.standard_in(
        bing,
        PayMethod::Monthly,
        "2027-01",
        None,
        "6,000.00",
        "原说明",
    );
    let ding = f.employee_in("T0004", "测试丁");
    f.standard_in(
        ding,
        PayMethod::Annual,
        "2026-01",
        Some("2026-12"),
        "150,000.00",
        "",
    );
    f.standard_in(ding, PayMethod::Annual, "2027-03", None, "160,000.00", "");
    (jia, yi, bing, ding)
}

// ---------- 验收用例 ----------

/// 预览的四种计数：新增、修改、跳过、问题（工号找不到、金额不是数字或为负、发法认不出、
/// 生效月份认不出、中间插一段造成重叠）；预览不写库。
#[test]
fn preview_counts_inserts_updates_unknown_numbers_and_bad_amounts() {
    let f = Fixture::new("preview");
    seed_for_preview(&f);
    let before = f.standard_count();

    let preview = f
        .service
        .preview_standards_import(&fixture_path())
        .expect("预览");
    assert_eq!(preview.file_name, "pay_standards.xlsx");
    assert_eq!(preview.sheet, "薪酬标准");
    assert_eq!(preview.rows, 9, "九行数据");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (1, 1, 1),
        "新增、修改、跳过各一条"
    );
    assert!(preview.has_errors, "有问题的行存在");
    assert_eq!(preview.problems.len(), 6, "六行有问题");

    // 问题是按 Excel 行号给的（表头在第 1 行，第 4～9 行数据在 Excel 的 5～10 行）
    let rows: Vec<u32> = preview.problems.iter().map(|(row, _)| *row).collect();
    assert_eq!(rows, [5, 6, 7, 8, 9, 10]);
    let texts: Vec<String> = preview
        .problems
        .iter()
        .map(|(_, text)| text.clone())
        .collect();
    assert!(
        texts[0].contains("工号「T9999」在员工档案里找不到"),
        "{}",
        texts[0]
    );
    assert!(texts[1].contains("「abc」不是金额"), "{}", texts[1]);
    assert!(texts[2].contains("金额不能是负数"), "{}", texts[2]);
    assert!(texts[3].contains("发法「日结」认不出"), "{}", texts[3]);
    assert!(
        texts[4].contains("生效月份「2027-13」认不出"),
        "{}",
        texts[4]
    );
    // 中间插一段的重叠：文字是领域层的原话
    assert!(
        texts[5].contains("重叠") && texts[5].contains("2027-01") && texts[5].contains("2027-03"),
        "{}",
        texts[5]
    );

    // 预览不写库
    assert_eq!(f.standard_count(), before, "预览前后薪酬标准的条数一样");
    assert_eq!(
        f.shape_of(f.employee_id("T0002"))[0].2,
        yuan("6,000.00"),
        "乙的那一段没有动"
    );
}

/// 有错误的行时确认导入什么都不做：备份也不做（先只读地校验），库里一条都没动，没有留痕、没有日志。
#[test]
fn apply_does_nothing_and_makes_no_backup_when_there_are_errors() {
    let f = Fixture::new("reject");
    seed_for_preview(&f);
    let before_count = f.standard_count();
    let backups_before = f.service.backups().expect("看备份").len();

    let error = f
        .service
        .apply_standards_import(&fixture_path())
        .expect_err("有问题的行，导入被拒");
    assert_eq!(
        message_of(error),
        "还有 6 行有问题没有解决，解决之后才能导入"
    );

    assert_eq!(
        f.service.backups().expect("看备份").len(),
        backups_before,
        "没有做备份"
    );
    assert_eq!(f.standard_count(), before_count, "库一条都没动");
    assert_eq!(
        f.shape_of(f.employee_id("T0002")).len(),
        1,
        "乙还是原来的一段"
    );
    f.raw(|conn| {
        let batches: i64 = conn
            .query_row("SELECT COUNT(*) FROM import_batch", [], |row| row.get(0))
            .expect("数批次");
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM import_row", [], |row| row.get(0))
            .expect("数留痕");
        assert_eq!((batches, rows), (0, 0), "没有留痕");
    });
    assert!(
        f.audit(codes::audit::IMPORT, codes::entity::SALARY_STANDARD)
            .is_empty(),
        "没有日志"
    );
}

/// 确认导入先做 `before-import-` 备份再写入；写入后现行的一段正确衔接
/// （原来一直有效的一段截止到新一段生效月份的上一个月）；每一行的原始值留痕。
#[test]
fn apply_backs_up_before_import_and_links_the_new_segments() {
    let f = Fixture::new("link");
    let jia = f.employee_in("T0001", "测试甲");
    f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00", "");
    let yi = f.employee_in("T0002", "测试乙");

    let rows = vec![
        StandardsImportRow {
            employee_no: "T0001".to_string(),
            name: "测试甲".to_string(),
            method: PayMethod::Monthly,
            amount_cents: yuan("6,000.00"),
            effective_from: ym("2027-03"),
            note: "调标".to_string(),
        },
        StandardsImportRow {
            employee_no: "T0002".to_string(),
            name: "测试乙".to_string(),
            method: PayMethod::Monthly,
            amount_cents: yuan("5,000.00"),
            effective_from: ym("2027-01"),
            note: String::new(),
        },
    ];
    let path = f.path().join("link.xlsx");
    write_standards_workbook(&path, &rows).expect("写导入文件");

    let result = f.service.apply_standards_import(&path).expect("导入");
    assert!(
        result.backup.is_file(),
        "导入前自动备份：{}",
        result.backup.display()
    );
    assert!(
        result
            .backup
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("before-import-")),
        "{}",
        result.backup.display()
    );
    assert_eq!((result.inserted, result.updated, result.skipped), (2, 0, 0));
    assert_ne!(result.batch_id, 0, "批次号回填");

    // 新的一段接在后面：原来一直有效的一段自动截止到 2027-02
    assert_eq!(
        f.shape_of(jia),
        vec![
            (
                ym("2026-01"),
                Some(ym("2027-02")),
                yuan("150,000.00"),
                false
            ),
            (ym("2027-03"), None, yuan("6,000.00"), false),
        ]
    );
    let old = f
        .service
        .current_salary_standard(jia, pay("2027-02"))
        .expect("取现行")
        .expect("2027-02 还是原来的一段");
    assert_eq!(
        (old.method, old.amount_cents),
        (PayMethod::Annual, yuan("150,000.00"))
    );
    let new = f
        .service
        .current_salary_standard(jia, pay("2027-03"))
        .expect("取现行")
        .expect("2027-03 是新的一段");
    assert_eq!(
        (new.method, new.amount_cents, new.note.as_str(), new.source),
        (
            PayMethod::Monthly,
            yuan("6,000.00"),
            "调标",
            StandardSource::Manual
        )
    );
    let yi_current = f
        .service
        .current_salary_standard(yi, pay("2027-01"))
        .expect("取现行")
        .expect("乙导入后有了");
    assert_eq!(yi_current.amount_cents, yuan("5,000.00"));

    // 每一行的原始值留痕：批次两行，行号、种类、原文都在
    f.raw(|conn| {
        let rows = repo::system::import_rows(conn, result.batch_id).expect("读留痕");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].row_no, rows[0].status.as_str()), (2, "inserted"));
        assert_eq!((rows[1].row_no, rows[1].status.as_str()), (3, "inserted"));
        assert_eq!(rows[0].sheet, "薪酬标准");
        assert!(rows[0].raw_json.contains("T0001"), "{}", rows[0].raw_json);
    });
}

/// 导入记一条操作日志：类型 `import`、对象 `salary_standard`、编号是批次号；
/// 摘要写明新增修改跳过各几条、文件名和备份位置；摘要不写金额。
#[test]
fn apply_is_logged() {
    let f = Fixture::new("logs");
    let jia = f.employee_in("T0001", "测试甲");
    f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00", "");
    f.employee_in("T0002", "测试乙");

    let rows = vec![
        StandardsImportRow {
            employee_no: "T0001".to_string(),
            name: "测试甲".to_string(),
            method: PayMethod::Monthly,
            amount_cents: yuan("6,000.00"),
            effective_from: ym("2027-03"),
            note: String::new(),
        },
        StandardsImportRow {
            employee_no: "T0002".to_string(),
            name: "测试乙".to_string(),
            method: PayMethod::Monthly,
            amount_cents: yuan("5,000.00"),
            effective_from: ym("2027-01"),
            note: String::new(),
        },
    ];
    let path = f.path().join("logs.xlsx");
    write_standards_workbook(&path, &rows).expect("写导入文件");
    let result = f.service.apply_standards_import(&path).expect("导入");

    let entries = f.audit(codes::audit::IMPORT, codes::entity::SALARY_STANDARD);
    assert_eq!(entries.len(), 1, "一条日志");
    assert_eq!(entries[0].actor, BY);
    assert_eq!(
        entries[0].entity_id,
        result.batch_id.to_string(),
        "编号是批次号"
    );
    let summary = &entries[0].summary;
    assert!(
        summary.contains("导入薪酬标准：新增 2 条、修改 0 条、跳过 0 条"),
        "{summary}"
    );
    assert!(summary.contains("文件 logs.xlsx"), "{summary}");
    assert!(summary.contains("导入前的数据备份在"), "{summary}");
    for amount in ["6,000.00", "5,000.00", "150,000.00", "160,000.00"] {
        assert!(!summary.contains(amount), "日志不写金额：{summary}");
    }
}

/// [`write_standards_workbook`] 写出的文件能被 [`hr_app::HrService::preview_standards_import`]
/// 读回：行数、金额、生效月份、发法、说明都一样（读不回来就是两边有一边写错了格式）。
#[test]
fn the_workbook_written_by_the_fixture_function_reads_back() {
    let f = Fixture::new("roundtrip");
    for (no, name) in [
        ("T0001", "测试甲"),
        ("T0002", "测试乙"),
        ("T0003", "测试丙"),
    ] {
        f.employee_in(no, name);
    }
    let rows = vec![
        StandardsImportRow {
            employee_no: "T0001".to_string(),
            name: "测试甲".to_string(),
            method: PayMethod::Annual,
            amount_cents: yuan("123,456.78"),
            effective_from: ym("2027-03"),
            note: "备注甲".to_string(),
        },
        StandardsImportRow {
            employee_no: "T0002".to_string(),
            name: "测试乙".to_string(),
            method: PayMethod::Monthly,
            amount_cents: yuan("6,000.00"),
            effective_from: ym("2027-01"),
            note: String::new(),
        },
        StandardsImportRow {
            employee_no: "T0003".to_string(),
            name: "测试丙".to_string(),
            method: PayMethod::Monthly,
            amount_cents: yuan("0.01"),
            effective_from: ym("2027-02"),
            note: "备注丙".to_string(),
        },
    ];
    let path = f.path().join("roundtrip.xlsx");
    write_standards_workbook(&path, &rows).expect("写夹具文件");

    let preview = f.service.preview_standards_import(&path).expect("预览");
    assert_eq!(preview.rows, 3, "三行都读到");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (3, 0, 0)
    );
    assert!(
        !preview.has_errors,
        "没有认不出的格子：{:?}",
        preview.problems
    );

    let result = f.service.apply_standards_import(&path).expect("导入");
    assert_eq!((result.inserted, result.updated, result.skipped), (3, 0, 0));
    // 写进去的每一段和夹具行一致：发法、金额、生效月份、说明
    for row in &rows {
        let employee = f.employee_id(&row.employee_no);
        let stored = f
            .service
            .current_salary_standard(employee, pay(&row.effective_from.display()))
            .expect("取现行")
            .expect("导入后有了");
        assert_eq!(stored.method, row.method, "{}", row.employee_no);
        assert_eq!(stored.amount_cents, row.amount_cents, "{}", row.employee_no);
        assert_eq!(
            stored.effective_from, row.effective_from,
            "{}",
            row.employee_no
        );
        assert_eq!(stored.effective_to, None, "{}", row.employee_no);
        assert_eq!(stored.note, row.note, "{}", row.employee_no);
    }
}

/// 同一人一个文件里写几行，是批量导入的正常用法（历史几段一次导入、调标分两步）：
/// 库里有一段一直有效的，同一文件两行接在后面 → 预览新增 2、没有问题；写入后三段自动衔接、
/// 起止逐段断言（原来那段截止到新一段的上一个月，中间那段截止到再下一段的上一个月）。
#[test]
fn two_rows_for_one_person_in_one_file_link_and_land_together() {
    let f = Fixture::new("two_rows");
    let jia = f.employee_in("T0001", "测试甲");
    f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00", "");

    let path = f.path().join("two_rows.xlsx");
    write_raw_workbook(
        &path,
        &[
            ["T0001", "测试甲", "固定月金额", "6000", "2027-01", ""].map(String::from),
            ["T0001", "测试甲", "固定月金额", "7000", "2028-01", ""].map(String::from),
        ],
    );
    let preview = f.service.preview_standards_import(&path).expect("预览");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (2, 0, 0),
        "两行都是新增"
    );
    assert!(
        !preview.has_errors,
        "接在后面的两行不报重叠：{:?}",
        preview.problems
    );

    let result = f.service.apply_standards_import(&path).expect("导入");
    assert_eq!((result.inserted, result.updated, result.skipped), (2, 0, 0));
    assert_eq!(
        f.shape_of(jia),
        vec![
            (
                ym("2026-01"),
                Some(ym("2026-12")),
                yuan("150,000.00"),
                false
            ),
            (ym("2027-01"), Some(ym("2027-12")), yuan("6,000.00"), false),
            (ym("2028-01"), None, yuan("7,000.00"), false),
        ],
        "三段自动衔接：前两段各截止到下一段的上一个月"
    );
    for (month, method, amount) in [
        ("2026-06", PayMethod::Annual, yuan("150,000.00")),
        ("2027-06", PayMethod::Monthly, yuan("6,000.00")),
        ("2028-06", PayMethod::Monthly, yuan("7,000.00")),
    ] {
        let current = f
            .service
            .current_salary_standard(jia, pay(month))
            .expect("取现行")
            .unwrap_or_else(|| panic!("{month} 应当有一段"));
        assert_eq!(
            (current.method, current.amount_cents),
            (method, amount),
            "{month}"
        );
    }
}

/// 库里没有任何旧段，同一人三行 → 预览新增 3、没有问题；写入后三段衔接，逐段断言。
#[test]
fn three_rows_for_one_person_without_an_old_segment_land_together() {
    let f = Fixture::new("three_rows");
    let jia = f.employee_in("T0001", "测试甲");

    let path = f.path().join("three_rows.xlsx");
    write_raw_workbook(
        &path,
        &[
            ["T0001", "测试甲", "固定月金额", "6000", "2027-01", ""].map(String::from),
            ["T0001", "测试甲", "固定月金额", "6500", "2028-01", ""].map(String::from),
            ["T0001", "测试甲", "固定月金额", "7000", "2029-01", ""].map(String::from),
        ],
    );
    let preview = f.service.preview_standards_import(&path).expect("预览");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (3, 0, 0)
    );
    assert!(
        !preview.has_errors,
        "三行都接在后面，不报重叠：{:?}",
        preview.problems
    );

    let result = f.service.apply_standards_import(&path).expect("导入");
    assert_eq!((result.inserted, result.updated, result.skipped), (3, 0, 0));
    assert_eq!(
        f.shape_of(jia),
        vec![
            (ym("2027-01"), Some(ym("2027-12")), yuan("6,000.00"), false),
            (ym("2028-01"), Some(ym("2028-12")), yuan("6,500.00"), false),
            (ym("2029-01"), None, yuan("7,000.00"), false),
        ]
    );
}

/// 预览的计数就是写入的结果（同一人多行混着新增、修改、跳过）：文件里四行——
/// 新增 2027-01、把刚新增的改成 6500、新增 2028-01、再写一遍和 2028-01 完全一样的 →
/// 预览新增 2、修改 1、跳过 1，apply 的 (2, 1, 1) 和它一致，库里三段。
#[test]
fn preview_counts_match_the_apply_result_for_multiple_rows_of_one_person() {
    let f = Fixture::new("counts_match");
    let jia = f.employee_in("T0001", "测试甲");
    f.standard_in(jia, PayMethod::Annual, "2026-01", None, "150,000.00", "");

    let path = f.path().join("counts_match.xlsx");
    write_raw_workbook(
        &path,
        &[
            // 第 1 行新增；第 2 行同一个生效月份、金额不一样，是修改
            ["T0001", "测试甲", "固定月金额", "6000", "2027-01", ""].map(String::from),
            ["T0001", "测试甲", "固定月金额", "6500", "2027-01", ""].map(String::from),
            // 第 3 行新增（第 1 行刚写下的那段自动截止到 2027-12）；第 4 行和它完全一样，是跳过
            ["T0001", "测试甲", "固定月金额", "7000", "2028-01", ""].map(String::from),
            ["T0001", "测试甲", "固定月金额", "7000", "2028-01", ""].map(String::from),
        ],
    );
    let preview = f.service.preview_standards_import(&path).expect("预览");
    assert_eq!(preview.rows, 4);
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (2, 1, 1),
        "第 1、3 行新增，第 2 行改第 1 行刚写下的，第 4 行和第 3 行一模一样"
    );
    assert!(
        !preview.has_errors,
        "混着几行的文件不报重叠：{:?}",
        preview.problems
    );

    let result = f.service.apply_standards_import(&path).expect("导入");
    assert_eq!(
        (result.inserted, result.updated, result.skipped),
        (preview.to_insert, preview.to_update, preview.to_skip),
        "写入的计数和预览一致"
    );
    assert_eq!(
        f.shape_of(jia),
        vec![
            (
                ym("2026-01"),
                Some(ym("2026-12")),
                yuan("150,000.00"),
                false
            ),
            (ym("2027-01"), Some(ym("2027-12")), yuan("6,500.00"), false),
            (ym("2028-01"), None, yuan("7,000.00"), false),
        ]
    );
}
