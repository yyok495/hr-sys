//! WP19 的验收：扣缴端税额文件、扣除记录、工资表模板三个导入
//! （`hr_app::pay::tax_import`、`hr_app::pay::sheet_import`）。
//!
//! 真的开一个数据文件、真的走 `HrService` 上的用例；员工档案、名单、已有的扣除记录用
//! `hr-storage` 的仓储函数直接写进同一个数据文件（编造的数据），工资月份走服务层的
//! `create_period`。覆盖的验收点（总纲 WP19、存储与服务分册第八节的用例清单）：
//! `.xls` 和 `.xlsx` 都能读；税额文件预览列出对得上的、工号重复的、对不上的；未匹配的行
//! 只是跳过、不拦其余的行；姓名和工号不一致时以工号为准并提醒；税额不是数的行整批不写
//! （备份也不做）；`write_agent_tax_workbook` 写出的文件能被预览读回；工资表模板只取手工列、
//! 预览和粘贴同一个格式（`changes` 原样交给 `set_entries(.., EntrySource::Imported)`，
//! 备注那一列也进来）；按姓名认不出人的行整批被拒；扣除记录导入拒绝重叠、有错整批不写；
//! 两个 `apply` 先做 `before-import-` 备份、留痕、记日志。
//!
//! 人名、工号、身份证号、金额全部编造（"测试甲"……、不存在的地址码 `000000`）；金额期望值写成
//! `yuan("123.45")` 这样的以元为单位的形式，由领域层的 `money::parse_cents` 换成整数"分"（不用浮点）。
//! 每个测试用自己的临时目录（系统临时目录下带进程号的本项目专属目录），测完清理。
//!
//! `.xls` 的夹具没有提交进仓库：`rust_xlsxwriter` 写不出 `.xls`（一期的 `roster.xls` 是用 Excel
//! 另存的，本机跑不了 Excel），所以测试里带了一个 [`write_minimal_xls`]——手工拼一个最小的
//! BIFF8 文件（CFB 容器 + calamine 认识的最少记录），读得回来才算数。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use calamine::{Reader, open_workbook_auto};
use hr_app::pay::tax_import::{AgentTaxImportRow, write_agent_tax_workbook};
use hr_app::pay::view::EntrySource;
use hr_app::{AppError, HrService};
use hr_domain::civil::Date;
use hr_domain::dates::{YearMonth, parse_day};
use hr_domain::model::codes;
use hr_domain::model::{AuditEntry, Employee, EmployeeId, EmployeeInput};
use hr_domain::money::parse_cents;
use hr_domain::pay_model::{
    PayMethod, PayMonth, PayPeriodId, PayRule, PayRuleId, SalaryStandard, SalaryStandardId,
    StandardSource, TaxDeduction, TaxDeductionId, TaxPeriod,
};
use hr_storage::repo;
use rusqlite::Connection;
use rust_xlsxwriter::Workbook;

/// 服务层的操作人（日志里记的名字）。
const BY: &str = "测试用户";
/// 直接写库时用的时间。
const AT: &str = "2027-03-01 09:00:00";
/// 测试的工资月份。
const MONTH: &str = "2027-01";

/// 给编造的身份证号编流水号，保证两个人不一样。
static ID_SEQUENCE: AtomicU32 = AtomicU32::new(1);

/// 以元为单位的金额换成整数"分"（`123.45` → 12345）。
fn yuan(text: &str) -> i64 {
    parse_cents(text)
        .expect("金额写法有效")
        .expect("不是空金额")
}

fn pay(text: &str) -> PayMonth {
    PayMonth::parse(text).expect("测试工资月份有效")
}

fn day(text: &str) -> Date {
    parse_day(text, "date").expect("测试日期有效")
}

/// 用例被拒时给使用者看的那句话（服务层自己给的一句）。
fn message_of(error: AppError) -> String {
    match error {
        AppError::Message(text) => text,
        other => panic!("应当是一句话，实际是 {other:?}"),
    }
}

/// 用例被拒时给界面的那组问题（[`AppError::Issues`]）：字段和说明。
fn issues_of(error: AppError) -> Vec<(Option<&'static str>, String)> {
    match error {
        AppError::Issues(issues) => issues
            .errors
            .into_iter()
            .map(|error| (error.field, error.message))
            .collect(),
        other => panic!("应当是一组问题，实际是 {other:?}"),
    }
}

// ---------- 夹具 ----------

/// 测试专用的临时数据目录，测完整个删掉。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "hr_sys_app_pay_imports_{tag}_{}",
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

    /// 登记一个 2015-07-01 入职、在岗的人：在 2027-01 的名单里。身份证号用不存在的地址码，全部编造。
    fn employee_in(&self, employee_no: &str, name: &str) -> EmployeeId {
        self.employee_joining(employee_no, name, "2015-07-01")
    }

    /// 登记一个指定日期入职、在岗的人：入职日期晚于工资月份时，他不在那个月的名单里。
    /// 在岗状态要显式给"在岗"：名单规则按它（和入职日期）认人，空状态进不了名单。
    fn employee_joining(&self, employee_no: &str, name: &str, entry: &str) -> EmployeeId {
        let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.raw(|conn| {
            let input = EmployeeInput {
                employee_no: employee_no.to_string(),
                name: name.to_string(),
                id_number: format!("00000020150701{sequence:04}"),
                company_entry_date: Some(day(entry)),
                first_entry_date: Some(day(entry)),
                employment_status: codes::status::ON_DUTY.to_string(),
                ..EmployeeInput::default()
            };
            let mut employee = Employee::new(input);
            repo::employee::insert_employee(conn, &mut employee, AT, BY).expect("写员工");
            employee.id
        })
    }

    /// 建工资月份 2027-01（走服务层，名单按规则带出），返回月份记录编号。
    fn period(&self) -> PayPeriodId {
        self.service
            .create_period(pay(MONTH), day("2027-02-10"), None)
            .expect("建工资月份")
            .id
    }

    /// 关掉某人本月的计发（原因用预置的「借调」）。
    fn exclude(&self, employee: EmployeeId) {
        self.service
            .set_included(pay(MONTH), employee, false, "secondment", "")
            .expect("关掉计发");
    }

    /// 某人本月的名单行：扣缴端税额有没有写上、计发开关。
    fn member_agent_tax(&self, period: PayPeriodId, employee: EmployeeId) -> (Option<i64>, bool) {
        self.raw(|conn| {
            let member = repo::pay::pay_member_of(conn, period, employee)
                .expect("读名单行")
                .expect("在名单里");
            (member.agent_tax_cents, member.included)
        })
    }

    /// 直接往库里写一段薪酬标准（不走服务层，给"封账要干跑一遍"的算薪备好输入）。
    fn standard_in(&self, employee: EmployeeId, method: PayMethod, from: &str, amount: &str) {
        let mut standard = SalaryStandard {
            id: SalaryStandardId(0),
            employee_id: employee,
            method,
            effective_from: YearMonth::parse(from).expect("测试年月有效"),
            effective_to: None,
            amount_cents: yuan(amount),
            source: StandardSource::Manual,
            note: String::new(),
            voided: false,
        };
        self.raw(|conn| {
            repo::pay::insert_salary_standard(conn, &mut standard, AT, BY).expect("写薪酬标准");
        });
    }

    /// 直接往库里写一条扣除记录（不走服务层，摆好"修改 / 跳过 / 重叠"之前的样子）；
    /// `to` 是截止的税款所属期，`None` 是一直有效；金额以元为单位给。
    fn deduction_in(
        &self,
        employee: EmployeeId,
        kind: &str,
        from: &str,
        to: Option<&str>,
        amount: &str,
    ) -> TaxDeductionId {
        let mut record = TaxDeduction {
            id: TaxDeductionId(0),
            employee_id: employee,
            kind: kind.to_string(),
            amount_cents: yuan(amount),
            start_month: TaxPeriod(YearMonth::parse(from).expect("测试年月有效")),
            end_month: to
                .map(|to| YearMonth::parse(to).expect("测试年月有效"))
                .map(TaxPeriod),
            note: String::new(),
            voided: false,
        };
        self.raw(|conn| {
            repo::pay::insert_tax_deduction(conn, &mut record, AT, BY).expect("写扣除记录");
        });
        record.id
    }

    /// 库里扣除记录的条数（含作废的）：判断"导入有没有写进去"用。
    fn deduction_count(&self) -> usize {
        self.raw(|conn| {
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM tax_deduction", [], |row| row.get(0))
                .expect("数扣除记录");
            count as usize
        })
    }

    /// 库里某个人某种扣除的现行各段："起始、截止、金额"，按起始月排列。
    fn deduction_shape(
        &self,
        employee: EmployeeId,
        kind: &str,
    ) -> Vec<(String, Option<String>, i64)> {
        self.raw(|conn| {
            let mut records =
                repo::pay::tax_deductions(conn, Some(employee), false).expect("读扣除记录");
            records.retain(|record| record.kind == kind);
            records.sort_by_key(|record| record.start_month);
            records
                .into_iter()
                .map(|record| {
                    (
                        record.start_month.display(),
                        record.end_month.map(|end| end.display()),
                        record.amount_cents,
                    )
                })
                .collect()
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

    /// 导入批次和留痕行的条数：判断"有没有留痕"用。
    fn trace_counts(&self) -> (usize, usize) {
        self.raw(|conn| {
            let batches: i64 = conn
                .query_row("SELECT COUNT(*) FROM import_batch", [], |row| row.get(0))
                .expect("数批次");
            let rows: i64 = conn
                .query_row("SELECT COUNT(*) FROM import_row", [], |row| row.get(0))
                .expect("数留痕");
            (batches as usize, rows as usize)
        })
    }
}

// ---------- 导入文件的写法 ----------

/// 用 `write_agent_tax_workbook` 写一个扣缴端税额文件（编造的行）。
fn agent_workbook(path: &Path, rows: &[(&str, &str, &str)]) {
    let rows: Vec<AgentTaxImportRow> = rows
        .iter()
        .map(|(no, name, amount)| AgentTaxImportRow {
            employee_no: (*no).to_string(),
            name: (*name).to_string(),
            agent_cents: yuan(amount),
        })
        .collect();
    write_agent_tax_workbook(path, &rows).expect("写导入文件");
}

/// 用原始文字写一个扣缴端税额文件（可以写故意写错的行）。
fn agent_raw_workbook(path: &Path, rows: &[&[&str]]) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("扣缴端税额").expect("工作表名");
    for (index, text) in ["工号", "姓名", "本期税额"].iter().enumerate() {
        sheet.write_string(0, index as u16, *text).expect("表头");
    }
    for (index, row) in rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            sheet
                .write_string((index + 1) as u32, column as u16, *cell)
                .expect("写一格");
        }
    }
    book.save(path).expect("写文件");
}

/// 用原始文字写一个扣除记录文件（可以写故意写错的行）。
fn deduction_workbook(path: &Path, rows: &[&[&str]]) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("扣除记录").expect("工作表名");
    for (index, text) in [
        "工号",
        "姓名",
        "扣除项目",
        "每月金额（元）",
        "起始",
        "结束",
        "备注",
    ]
    .iter()
    .enumerate()
    {
        sheet.write_string(0, index as u16, *text).expect("表头");
    }
    for (index, row) in rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            sheet
                .write_string((index + 1) as u32, column as u16, *cell)
                .expect("写一格");
        }
    }
    book.save(path).expect("写文件");
}

/// 写一个工资表模板文件（.xlsx）。`headers` 和每行的列数一致，借不同的表头证明
/// "只认手工列、其余列忽略"。
fn sheet_workbook(path: &Path, headers: &[&str], rows: &[&[&str]]) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("工资表").expect("工作表名");
    for (index, text) in headers.iter().enumerate() {
        sheet.write_string(0, index as u16, *text).expect("表头");
    }
    for (index, row) in rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            sheet
                .write_string((index + 1) as u32, column as u16, *cell)
                .expect("写一格");
        }
    }
    book.save(path).expect("写文件");
}

// ---------- 最小的 .xls（BIFF8） ----------

/// 一个 .xls 单元格：文字或数值。
enum XlsCell {
    Text(String),
    Number(f64),
}

/// 一条 BIFF8 记录：类型（2 字节）+ 长度（2 字节）+ 数据。
fn biff_record(typ: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data.len() + 4);
    bytes.extend_from_slice(&typ.to_le_bytes());
    bytes.extend_from_slice(&(data.len() as u16).to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}

/// BOF（子流开头）：BIFF8 的版本号 0x0600，加子流的种类（工作簿 0x0005 / 工作表 0x0010）。
/// calamine 只读前 4 个字节，后面的按规范补齐到 16 字节。
fn biff_bof(substream: u16) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&0x0600u16.to_le_bytes());
    data.extend_from_slice(&substream.to_le_bytes());
    data.extend_from_slice(&[0u8; 12]);
    biff_record(0x0809, &data)
}

/// LABEL（文字格）：行、列、格式号，接 XLUnicodeString（字符数 + 标志位 + UTF-16 字符）。
fn biff_label(row: u16, col: u16, text: &str) -> Vec<u8> {
    let units: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let mut data = Vec::new();
    data.extend_from_slice(&row.to_le_bytes());
    data.extend_from_slice(&col.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&(text.chars().count() as u16).to_le_bytes());
    data.push(0x01); // 标志位：字符是 UTF-16
    data.extend_from_slice(&units);
    biff_record(0x0204, &data)
}

/// NUMBER（数值格）：行、列、格式号，接 8 字节的 IEEE 双精度。
fn biff_number(row: u16, col: u16, value: f64) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&row.to_le_bytes());
    data.extend_from_slice(&col.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&value.to_le_bytes());
    biff_record(0x0203, &data)
}

/// BoundSheet8（工作簿全局流里的工作表登记）：子流的偏移、可见性、种类、工作表名。
fn biff_bound_sheet(offset: u32, name: &str) -> Vec<u8> {
    let units: Vec<u8> = name
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    let mut data = Vec::new();
    data.extend_from_slice(&offset.to_le_bytes());
    data.push(0x00); // 可见
    data.push(0x00); // 种类：工作表
    data.push(name.chars().count() as u8);
    data.push(0x01); // 标志位：名字是 UTF-16
    data.extend_from_slice(&units);
    biff_record(0x0085, &data)
}

/// directory entry 里的名字：UTF-16 字符，带结尾的空字符（长度由调用方写到第 64 字节）。
fn cfb_name(name: &str) -> Vec<u8> {
    let mut units: Vec<u8> = name
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    units.extend_from_slice(&0u16.to_le_bytes());
    units
}

/// 一条 directory entry（128 字节）：名字、种类（2 流 / 5 根）、颜色、左右子、子、起始扇区、长度。
fn cfb_dir_entry(
    name: &str,
    obj_type: u8,
    left: u32,
    right: u32,
    child: u32,
    start: u32,
    size: u64,
) -> Vec<u8> {
    let mut entry = vec![0u8; 128];
    let name_bytes = cfb_name(name);
    entry[..name_bytes.len()].copy_from_slice(&name_bytes);
    let name_len = (name.chars().count() as u16 + 1) * 2; // 字符 + 结尾的空字符
    entry[64..66].copy_from_slice(&name_len.to_le_bytes());
    entry[66] = obj_type;
    entry[67] = 0x01; // 颜色：黑
    entry[68..72].copy_from_slice(&left.to_le_bytes());
    entry[72..76].copy_from_slice(&right.to_le_bytes());
    entry[76..80].copy_from_slice(&child.to_le_bytes());
    // 类 ID（80..96）、状态（96..100）、时间戳（100..116）全零
    entry[116..120].copy_from_slice(&start.to_le_bytes());
    entry[120..128].copy_from_slice(&size.to_le_bytes());
    entry
}

/// 手工拼一个最小的 `.xls`（BIFF8）文件：一张工作表，表头在第 1 行，`rows` 从第 2 行起，
/// 每行的格子文字或数值（列数和 `header` 一样）。
///
/// 本机没有 Excel，`rust_xlsxwriter` 又写不出 `.xls`，所以测试里自己造：外层是 CFB 容器
/// （512 字节扇区、根目录下一条"Workbook"流，流长凑到 512 的倍数且不小于 4096——超过
/// 小流上限就不用碰 MiniFAT），流里是 calamine 认识的最少几条 BIFF8 记录：
/// 工作簿全局子流 BOF + BoundSheet8 + EOF，垫一条没人认的记录把流凑长，然后工作表子流的
/// BOF + LABEL / NUMBER + EOF。这个文件只够"读出一张表"，写不出格式、公式这类东西——
/// 导入文件不需要它们。
fn write_minimal_xls(path: &Path, sheet_name: &str, header: &[&str], rows: &[Vec<XlsCell>]) {
    // 工作表子流：BOF + 表头（第 0 行）+ 数据行 + EOF
    let mut worksheet = biff_bof(0x0010);
    for (col, text) in header.iter().enumerate() {
        worksheet.extend_from_slice(&biff_label(0, col as u16, text));
    }
    for (row_index, row) in rows.iter().enumerate() {
        let row_no = (row_index + 1) as u16;
        for (col_index, cell) in row.iter().enumerate() {
            match cell {
                XlsCell::Text(text) => {
                    worksheet.extend_from_slice(&biff_label(row_no, col_index as u16, text));
                }
                XlsCell::Number(value) => {
                    worksheet.extend_from_slice(&biff_number(row_no, col_index as u16, *value));
                }
            }
        }
    }
    worksheet.extend_from_slice(&biff_record(0x000A, &[]));

    // 工作簿全局子流：BOF + BoundSheet8 + EOF。BoundSheet8 的长度是固定的（名字定了就定了），
    // 先按它算出工作表子流的偏移，再把它填进去
    let bound_sheet_len = 4 + 4 + 1 + 1 + 1 + 1 + 2 * sheet_name.chars().count();
    let fixed_len = 4 + 16 + bound_sheet_len + 4;
    let total = fixed_len + worksheet.len();
    // 流长凑到 512 的倍数且不小于 4096（超过小流上限，容器里就不用 MiniFAT）；
    // 垫至少放得下一条记录（4 字节）
    let mut padded = total.max(4096).div_ceil(512) * 512;
    if padded - total < 4 {
        padded += 512;
    }
    let pad_len = padded - total;
    let worksheet_at = (fixed_len + pad_len) as u32;

    let mut stream = biff_bof(0x0005);
    stream.extend_from_slice(&biff_bound_sheet(worksheet_at, sheet_name));
    stream.extend_from_slice(&biff_record(0x000A, &[]));
    // 垫：一条谁都不认的记录（0x01C1），读的人跳过它继续
    let pad = vec![0u8; pad_len - 4];
    stream.extend_from_slice(&biff_record(0x01C1, &pad));
    stream.extend_from_slice(&worksheet);

    // CFB 容器：512 字节的头 + FAT 扇区 + 目录扇区 + 流的数据扇区
    let stream_sectors = padded / 512;

    // FAT：[0] 是 FAT 自己，[1] 是目录链的结尾，流的数据扇区串成一条链
    let mut fat = vec![0xFFFFFFFFu32; 128];
    fat[0] = 0xFFFFFFFD; // FAT 扇区
    fat[1] = 0xFFFFFFFE; // 目录链只有一扇区，到此结束
    for index in 0..stream_sectors {
        fat[2 + index] = if index + 1 == stream_sectors {
            0xFFFFFFFE
        } else {
            3 + index as u32
        };
    }
    let fat_sector: Vec<u8> = fat.iter().flat_map(|value| value.to_le_bytes()).collect();

    // 目录：根 + Workbook（数据从扇区 2 起），再补两条空的凑满一扇区
    let mut directory = cfb_dir_entry("Root Entry", 5, 0xFFFFFFFF, 0xFFFFFFFF, 1, 0xFFFFFFFE, 0);
    directory.extend_from_slice(&cfb_dir_entry(
        "Workbook",
        2,
        0xFFFFFFFF,
        0xFFFFFFFF,
        0xFFFFFFFF,
        2,
        padded as u64,
    ));
    directory.extend_from_slice(&cfb_dir_entry("", 0, 0, 0, 0, 0, 0));
    directory.extend_from_slice(&cfb_dir_entry("", 0, 0, 0, 0, 0, 0));

    // 头：512 字节，字段的先后照 cfb crate 的 Header::read_from
    let mut header_bytes = vec![0u8; 512];
    header_bytes[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    header_bytes[24..26].copy_from_slice(&0x003Eu16.to_le_bytes()); // 小版本
    header_bytes[26..28].copy_from_slice(&3u16.to_le_bytes()); // 大版本：3（512 字节扇区）
    header_bytes[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes()); // 字节序
    header_bytes[30..32].copy_from_slice(&9u16.to_le_bytes()); // 扇区移位
    header_bytes[32..34].copy_from_slice(&6u16.to_le_bytes()); // 小扇区移位
    header_bytes[40..44].copy_from_slice(&0u32.to_le_bytes()); // 目录扇区数（V3 必须是 0）
    header_bytes[44..48].copy_from_slice(&1u32.to_le_bytes()); // FAT 扇区数
    header_bytes[48..52].copy_from_slice(&1u32.to_le_bytes()); // 目录的起始扇区
    header_bytes[56..60].copy_from_slice(&4096u32.to_le_bytes()); // 小流上限
    header_bytes[60..64].copy_from_slice(&0xFFFFFFFEu32.to_le_bytes()); // MiniFAT 起始（没有）
    header_bytes[64..68].copy_from_slice(&0u32.to_le_bytes()); // MiniFAT 扇区数
    header_bytes[68..72].copy_from_slice(&0xFFFFFFFEu32.to_le_bytes()); // 扩展 DIFAT 起始（没有）
    header_bytes[72..76].copy_from_slice(&0u32.to_le_bytes()); // 扩展 DIFAT 扇区数
    header_bytes[76..80].copy_from_slice(&0u32.to_le_bytes()); // DIFAT[0]：FAT 在扇区 0
    for value in header_bytes[80..512].chunks_mut(4) {
        value.copy_from_slice(&0xFFFFFFFFu32.to_le_bytes()); // DIFAT 其余是空扇区
    }

    let mut bytes = header_bytes;
    bytes.extend_from_slice(&fat_sector);
    bytes.extend_from_slice(&directory);
    bytes.extend_from_slice(&stream);
    std::fs::write(path, bytes).expect("写 .xls 文件");
}

// ---------- 扣缴端税额 ----------

/// `.xls` 和 `.xlsx` 都能读：同一份编造数据分别写成两种格式，预览读出来的分类一模一样
/// （.xlsx 用夹具函数写，.xls 用上面手工拼的最小 BIFF8 写）。
#[test]
fn xls_and_xlsx_are_both_read() {
    let f = Fixture::new("xls_xlsx");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    // 丙 2027-06 才入职：不在 2027-01 的名单里
    let _bing = f.employee_joining("T0003", "测试丙", "2027-06-01");
    let period = f.period();

    let xls = f.path().join("agent.xls");
    write_minimal_xls(
        &xls,
        "扣缴端税额",
        &["工号", "姓名", "本期税额"],
        &[
            vec![
                XlsCell::Text("T0001".to_string()),
                XlsCell::Text("测试甲".to_string()),
                XlsCell::Number(123.45),
            ],
            vec![
                XlsCell::Text("T0002".to_string()),
                XlsCell::Text("测试乙".to_string()),
                XlsCell::Number(88.0),
            ],
            vec![
                XlsCell::Text("T0003".to_string()),
                XlsCell::Text("测试丙".to_string()),
                XlsCell::Number(50.0),
            ],
        ],
    );

    let xlsx = f.path().join("agent.xlsx");
    agent_workbook(
        &xlsx,
        &[
            ("T0001", "测试甲", "123.45"),
            ("T0002", "测试乙", "88"),
            ("T0003", "测试丙", "50"),
        ],
    );

    let from_xls = f
        .service
        .preview_agent_tax_import(pay(MONTH), &xls)
        .expect("预览 .xls");
    let from_xlsx = f
        .service
        .preview_agent_tax_import(pay(MONTH), &xlsx)
        .expect("预览 .xlsx");

    for (preview, kind) in [(&from_xls, ".xls"), (&from_xlsx, ".xlsx")] {
        assert_eq!(
            preview
                .rows
                .iter()
                .map(|row| (row.employee_no.as_str(), row.agent_cents))
                .collect::<Vec<_>>(),
            vec![("T0001", yuan("123.45")), ("T0002", yuan("88"))],
            "{kind}：对得上的两行，金额是数值单元格读出来的"
        );
        assert_eq!(preview.rows[0].employee, jia);
        assert_eq!(preview.rows[1].employee, yi);
        assert_eq!(
            preview
                .unmatched
                .iter()
                .map(|(row, no)| (*row, no.as_str()))
                .collect::<Vec<_>>(),
            vec![(4, "T0003")],
            "{kind}：不在名单里的行提醒并跳过，不算错误"
        );
        assert!(!preview.has_errors, "{kind}");
        assert!(preview.duplicate_numbers.is_empty(), "{kind}");
        assert!(preview.bad_amounts.is_empty(), "{kind}");
        assert!(preview.name_mismatches.is_empty(), "{kind}");
    }
    // 两种格式读出来的行号、金额完全一致；文件名各自带各自的扩展名
    assert_eq!(from_xls.rows, from_xlsx.rows);
    assert_eq!(from_xls.unmatched, from_xlsx.unmatched);
    assert_eq!(
        (from_xls.file_name.as_str(), from_xlsx.file_name.as_str()),
        ("agent.xls", "agent.xlsx")
    );

    // 预览不写库：两个名单行的扣缴端税额都还是空
    assert_eq!(f.member_agent_tax(period, jia), (None, true));
    assert_eq!(f.member_agent_tax(period, yi), (None, true));
}

/// 预览列出对得上的、工号重复的、对不上的；重复的取第一次出现的；只有未匹配的行时
/// `has_errors` 是 `false`（工号找不到、不在名单里、本月不计发都不是错误）。
#[test]
fn the_agent_tax_preview_lists_matched_duplicate_and_unmatched_rows() {
    let f = Fixture::new("preview");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    let bing = f.employee_in("T0003", "测试丙");
    // 丁 2027-06 才入职，不在名单里
    let _ding = f.employee_joining("T0004", "测试丁", "2027-06-01");
    let period = f.period();
    // 丙本月不计发：扣缴端的数没有他的份
    f.exclude(bing);

    let path = f.path().join("preview.xlsx");
    agent_raw_workbook(
        &path,
        &[
            &["T0001", "测试甲", "100"], // 对得上
            &["T9999", "测试无", "5"],   // 工号找不到
            &["T0001", "测试甲", "200"], // 工号重复：取第一次的
            &["T0003", "测试丙", "30"],  // 本月不计发
            &["T0004", "测试丁", "20"],  // 不在名单里
        ],
    );
    let preview = f
        .service
        .preview_agent_tax_import(pay(MONTH), &path)
        .expect("预览");
    assert_eq!(preview.file_name, "preview.xlsx");
    assert_eq!(preview.rows.len(), 1, "只有甲对得上");
    assert_eq!(
        (preview.rows[0].employee, preview.rows[0].agent_cents),
        (jia, yuan("100"))
    );
    assert_eq!(
        preview
            .duplicate_numbers
            .iter()
            .map(|(row, no)| (*row, no.as_str()))
            .collect::<Vec<_>>(),
        vec![(4, "T0001")],
        "重复的是第 4 行（数据从 Excel 第 2 行起）"
    );
    assert_eq!(
        preview
            .unmatched
            .iter()
            .map(|(row, no)| (*row, no.as_str()))
            .collect::<Vec<_>>(),
        vec![(3, "T9999"), (5, "T0003"), (6, "T0004")],
        "找不到的、不计发的、不在名单里的都是未匹配"
    );
    assert!(preview.bad_amounts.is_empty());
    assert!(
        !preview.has_errors,
        "只有未匹配的行时不算有错误：{:?}",
        preview.bad_amounts
    );

    // 预览不写库
    for employee in [jia, yi, bing] {
        let (cents, _) = f.member_agent_tax(period, employee);
        assert_eq!(cents, None, "预览不写扣缴端税额");
    }
}

/// 未匹配的行只是跳过、不拦其余的行：确认导入后对得上的行写进名单行，
/// 未匹配的人不写，日志写明跳过几人，每一行都留痕。
#[test]
fn unmatched_rows_in_the_agent_tax_file_are_skipped_without_blocking_the_rest() {
    let f = Fixture::new("skip_unmatched");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    let bing = f.employee_in("T0003", "测试丙");
    let _ding = f.employee_joining("T0004", "测试丁", "2027-06-01");
    let period = f.period();
    f.exclude(bing);
    let backups_before = f.service.backups().expect("看备份").len();

    let path = f.path().join("skip.xlsx");
    agent_raw_workbook(
        &path,
        &[
            &["T0001", "测试甲", "100"],
            &["T9999", "测试无", "5"],
            &["T0003", "测试丙", "30"],
            &["T0002", "测试乙", "66.5"],
        ],
    );
    let written = f
        .service
        .apply_agent_tax_import(pay(MONTH), &path)
        .expect("导入");
    assert_eq!(written, 2, "只写对得上的两行");

    // 对得上的写进名单行；跳过的人没写
    assert_eq!(f.member_agent_tax(period, jia), (Some(yuan("100")), true));
    assert_eq!(f.member_agent_tax(period, yi), (Some(yuan("66.5")), true));
    let (bing_cents, bing_included) = f.member_agent_tax(period, bing);
    assert_eq!(bing_cents, None, "不计发的人不写");
    assert!(!bing_included);

    // 先备份再写入
    let backups = f.service.backups().expect("看备份");
    assert_eq!(backups.len(), backups_before + 1, "导入前自动备份了一次");
    assert!(
        backups.iter().any(|backup| backup
            .path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("before-import-"))),
        "{:?}",
        backups
    );

    // 每一行的原始值留痕：4 行，2 写入、2 跳过，种类是"扣缴端税额"
    let (batches, rows) = f.trace_counts();
    assert_eq!((batches, rows), (1, 4), "一个批次、四行留痕");
    f.raw(|conn| {
        // 这个测试的库里只有这一个批次，编号是 1
        let rows = repo::system::import_rows(conn, 1).expect("读留痕");
        let by_row: Vec<(u32, String)> = rows
            .iter()
            .map(|row| (row.row_no, row.status.clone()))
            .collect();
        assert_eq!(
            by_row,
            vec![
                (2, "updated".to_string()),
                (3, "skipped".to_string()),
                (4, "skipped".to_string()),
                (5, "updated".to_string()),
            ]
        );
        assert_eq!(rows[0].sheet, "扣缴端税额");
        assert!(rows[0].raw_json.contains("T0001"), "{}", rows[0].raw_json);
    });

    // 日志：tax_check / pay_period / 月份，摘要写明文件名和跳过几人，不写金额
    let entries = f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD);
    assert_eq!(entries.len(), 1, "一条日志");
    assert_eq!(entries[0].actor, BY);
    assert_eq!(entries[0].entity_id, MONTH);
    let summary = &entries[0].summary;
    assert!(
        summary.contains(&format!("录入 {MONTH} 的扣缴端税额：2 人")),
        "{summary}"
    );
    assert!(summary.contains("从文件 skip.xlsx 导入"), "{summary}");
    assert!(
        summary.contains("跳过 2 人：不在名单里或本月不计发"),
        "{summary}"
    );
    for amount in ["100", "66.5", "30", "5"] {
        assert!(!summary.contains(amount), "日志不写金额：{summary}");
    }
}

/// 姓名和工号不一致时以工号为准：照样写，预览里提醒一句。
#[test]
fn a_name_mismatch_keeps_the_employee_number_and_warns() {
    let f = Fixture::new("name_mismatch");
    let jia = f.employee_in("T0001", "测试甲");
    let period = f.period();

    let path = f.path().join("mismatch.xlsx");
    agent_raw_workbook(&path, &[&["T0001", "甲错名", "50"]]);
    let preview = f
        .service
        .preview_agent_tax_import(pay(MONTH), &path)
        .expect("预览");
    assert_eq!(preview.rows.len(), 1, "以工号为准，这一行照样可写");
    assert_eq!(preview.rows[0].employee, jia);
    assert_eq!(preview.rows[0].name, "测试甲", "名字取档案里的");
    assert_eq!(
        preview
            .name_mismatches
            .iter()
            .map(|(row, file_name, stored_name)| (*row, file_name.as_str(), stored_name.as_str()))
            .collect::<Vec<_>>(),
        vec![(2, "甲错名", "测试甲")],
        "提醒文件里的名字和档案对不上"
    );
    assert!(!preview.has_errors);

    let written = f
        .service
        .apply_agent_tax_import(pay(MONTH), &path)
        .expect("导入");
    assert_eq!(written, 1);
    assert_eq!(f.member_agent_tax(period, jia), (Some(yuan("50")), true));
}

/// 税额不是数（或为负）的行是错误：确认导入什么都不做——备份也不做，库、留痕、日志都没有。
#[test]
fn a_bad_amount_in_the_agent_tax_file_writes_nothing() {
    let f = Fixture::new("bad_amount");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    let period = f.period();
    let backups_before = f.service.backups().expect("看备份").len();

    let path = f.path().join("bad.xlsx");
    agent_raw_workbook(
        &path,
        &[
            &["T0001", "测试甲", "100"],
            &["T0002", "测试乙", "abc"],
            &["T0003", "测试丙", "-5"],
        ],
    );
    let preview = f
        .service
        .preview_agent_tax_import(pay(MONTH), &path)
        .expect("预览");
    assert_eq!(
        preview
            .bad_amounts
            .iter()
            .map(|(row, text)| (*row, text.as_str()))
            .collect::<Vec<_>>(),
        vec![(3, "abc"), (4, "-5")],
        "不是数和负数都在错误里，带着原文"
    );
    assert!(preview.has_errors);
    assert_eq!(preview.rows.len(), 1, "对得上的行照列");

    let error = f
        .service
        .apply_agent_tax_import(pay(MONTH), &path)
        .expect_err("有错误的行，导入被拒");
    assert_eq!(
        message_of(error),
        "还有 2 行的本期税额不是能用的数，解决之后才能导入"
    );
    assert_eq!(
        f.service.backups().expect("看备份").len(),
        backups_before,
        "没有做备份"
    );
    assert_eq!(f.member_agent_tax(period, jia), (None, true), "库没动");
    assert_eq!(f.member_agent_tax(period, yi), (None, true), "库没动");
    assert_eq!(f.trace_counts(), (0, 0), "没有留痕");
    assert!(
        f.audit(codes::audit::TAX_CHECK, codes::entity::PAY_PERIOD)
            .is_empty(),
        "没有日志"
    );
}

/// [`write_agent_tax_workbook`] 写出的文件能被 [`hr_app::HrService::preview_agent_tax_import`]
/// 读回：行数、金额一样（读不回来就是两边有一边写错了格式）；确认导入后写进名单行。
#[test]
fn the_agent_tax_workbook_written_by_the_fixture_function_reads_back() {
    let f = Fixture::new("roundtrip");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    let bing = f.employee_in("T0003", "测试丙");
    let period = f.period();

    let path = f.path().join("roundtrip.xlsx");
    agent_workbook(
        &path,
        &[
            ("T0001", "测试甲", "123.45"),
            ("T0002", "测试乙", "678.90"),
            ("T0003", "测试丙", "0.01"),
        ],
    );
    let preview = f
        .service
        .preview_agent_tax_import(pay(MONTH), &path)
        .expect("预览");
    assert_eq!(preview.rows.len(), 3, "三行都读到");
    assert!(
        !preview.has_errors,
        "没有认不出的格子：{:?}",
        preview.bad_amounts
    );
    assert_eq!(
        preview
            .rows
            .iter()
            .map(|row| row.agent_cents)
            .collect::<Vec<_>>(),
        vec![yuan("123.45"), yuan("678.90"), yuan("0.01")],
        "金额是数值单元格，逐分一样"
    );

    let written = f
        .service
        .apply_agent_tax_import(pay(MONTH), &path)
        .expect("导入");
    assert_eq!(written, 3);
    assert_eq!(
        f.member_agent_tax(period, jia),
        (Some(yuan("123.45")), true)
    );
    assert_eq!(f.member_agent_tax(period, yi), (Some(yuan("678.90")), true));
    assert_eq!(f.member_agent_tax(period, bing), (Some(yuan("0.01")), true));
}

/// 已作废的月份不能导入：封账的拦截是事务里第一件事，备份也不做。
#[test]
fn apply_agent_tax_import_refuses_a_voided_month() {
    let f = Fixture::new("voided");
    f.employee_in("T0001", "测试甲");
    f.period();
    f.service
        .void_period(pay(MONTH), "建重复了")
        .expect("作废月份");
    let backups_before = f.service.backups().expect("看备份").len();

    let path = f.path().join("voided.xlsx");
    agent_workbook(&path, &[("T0001", "测试甲", "100")]);
    let error = f
        .service
        .apply_agent_tax_import(pay(MONTH), &path)
        .expect_err("已作废的月份被拒");
    let text = message_of(error);
    assert!(text.contains("已作废，不能再修改"), "{text}");
    assert_eq!(
        f.service.backups().expect("看备份").len(),
        backups_before,
        "没有做备份"
    );
    assert_eq!(f.trace_counts(), (0, 0), "没有留痕");
}

/// [`write_agent_tax_workbook`] 写出的表头和预览这边认的表头文字一致（两边共用一套约定，
/// 这里锁住它）。
#[test]
fn the_agent_tax_workbook_headers_match_what_the_reader_expects() {
    let f = Fixture::new("headers");
    let path = f.path().join("headers.xlsx");
    agent_workbook(&path, &[]);
    let mut book = open_workbook_auto(&path).expect("打开");
    let sheet = book.sheet_names().first().cloned().expect("第一张工作表");
    let range = book.worksheet_range(&sheet).expect("读表");
    let header: Vec<String> = range
        .rows()
        .next()
        .expect("有表头")
        .iter()
        .map(|cell| cell.to_string())
        .collect();
    assert_eq!(header, ["工号", "姓名", "本期税额"]);
}

// ---------- 工资表模板 ----------

/// 现行表 11 列的表头（借它的列序证明"只取手工列"）。
const SHEET_HEADERS: [&str; 11] = [
    "序号",
    "姓名",
    "部门",
    "年度薪酬",
    "考勤扣款",
    "驻村补贴",
    "代扣养老",
    "代扣医疗",
    "代缴公积金",
    "备注",
    "应发工资",
];

/// 工资表模板只取手工列、预览和粘贴是同一个格式：预览里的 `changes` 原样交给
/// `set_entries(.., EntrySource::Imported)` 就写进去了，备注那一列（文字项）也进来；
/// 年度薪酬、公式列、序号这些非手工列被忽略；"代扣医疗"是合并数，只写进
/// 「代扣医疗基本险」，「大病医疗（固定金额）」那一项不动。
#[test]
fn a_sheet_file_only_takes_manual_columns_and_previews_like_a_paste() {
    let f = Fixture::new("sheet");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    f.period();

    let path = f.path().join("工资表.xlsx");
    sheet_workbook(
        &path,
        &SHEET_HEADERS,
        &[
            &[
                "1",
                "测试甲",
                "综合部",
                "150000",   // 年度薪酬：输入列，忽略
                "200",      // 考勤扣款
                "300",      // 驻村补贴
                "500",      // 代扣养老
                "88.4",     // 代扣医疗（合并数：只写进"代扣医疗基本险"）
                "1200",     // 代缴公积金
                "事假两天", // 备注（文字项）
                "4000",     // 应发工资：公式列，忽略
            ],
            &[
                "2",
                "测试乙",
                "综合部",
                "",
                "",
                "",
                "66",
                "",
                "",
                "备注乙",
                "",
            ],
        ],
    );

    let preview = f
        .service
        .preview_sheet_import(pay(MONTH), &path)
        .expect("预览");
    // 甲 6 格（考勤、驻村、养老、医疗、公积金、备注），乙 2 格（养老、备注）
    assert_eq!(preview.changes.len(), 8, "{:?}", preview.cells);
    assert_eq!(preview.employees, 2);
    assert_eq!(preview.error_cells, 0, "{:?}", preview.cells);
    assert_eq!(preview.rounded_cells, 0);
    // 年度薪酬、应发工资、序号都不生成改动
    let items: Vec<&str> = preview
        .changes
        .iter()
        .map(|change| change.item_code.as_str())
        .collect();
    assert!(
        !items.contains(&"annual_salary") && !items.contains(&"gross_pay"),
        "非手工列被忽略：{items:?}"
    );
    let jia_cells: Vec<(&str, Option<&str>, Option<&str>)> = preview
        .changes
        .iter()
        .filter(|change| change.employee == jia)
        .map(|change| {
            (
                change.item_code.as_str(),
                change.amount_text.as_deref(),
                change.text.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        jia_cells,
        vec![
            ("attendance_deduction", Some("200"), None),
            ("village_allowance", Some("300"), None),
            ("social_pension", Some("500"), None),
            ("social_medical", Some("88.4"), None),
            ("social_hpf", Some("1200"), None),
            ("remark", None, Some("事假两天")),
        ],
        "合并的代扣医疗只写进 social_medical，备注是文字项"
    );
    // 预览的格子和粘贴同一个格式：带工号、姓名、项目名称、新旧值
    let medical = preview
        .cells
        .iter()
        .find(|cell| cell.employee == jia && cell.item_code == "social_medical")
        .expect("预览里有代扣医疗那一格");
    assert_eq!(
        (medical.employee_no.as_str(), medical.name.as_str()),
        ("T0001", "测试甲")
    );
    assert_eq!(medical.item_label, "代扣医疗基本险");
    assert_eq!(medical.old_cents, None);
    assert_eq!(medical.new_cents, Some(yuan("88.4")));

    // 预览不写库
    let view_before = f.service.payroll(pay(MONTH)).expect("取页面");
    assert!(
        view_before
            .lines
            .iter()
            .all(|line| line.amounts.values().all(|value| value.is_none())),
        "预览前谁的格子里都没有数"
    );

    // 确认：预览里的 changes 原样交回去，来源是"导入"
    let report = f
        .service
        .set_entries(pay(MONTH), &preview.changes, EntrySource::Imported)
        .expect("写入");
    assert_eq!(report.source, EntrySource::Imported);
    assert_eq!(report.written, 8);

    // 写进去的每一格和文件一致；大病医疗那一项没有动（它本来就没有数）
    let view = f.service.payroll(pay(MONTH)).expect("取页面");
    let jia_line = view
        .lines
        .iter()
        .find(|line| line.employee_id == jia)
        .expect("甲在名单里");
    assert_eq!(
        jia_line.amounts.get("attendance_deduction"),
        Some(&Some(yuan("200")))
    );
    assert_eq!(
        jia_line.amounts.get("village_allowance"),
        Some(&Some(yuan("300")))
    );
    assert_eq!(
        jia_line.amounts.get("social_pension"),
        Some(&Some(yuan("500")))
    );
    assert_eq!(
        jia_line.amounts.get("social_medical"),
        Some(&Some(yuan("88.4"))),
        "合并数写进了代扣医疗基本险"
    );
    assert!(
        !jia_line.amounts.contains_key("social_critical_illness"),
        "大病医疗那一项没有动"
    );
    assert_eq!(
        jia_line.amounts.get("social_hpf"),
        Some(&Some(yuan("1200")))
    );
    assert_eq!(jia_line.texts.get("remark"), Some(&"事假两天".to_string()));
    let yi_line = view
        .lines
        .iter()
        .find(|line| line.employee_id == yi)
        .expect("乙在名单里");
    assert_eq!(
        yi_line.amounts.get("social_pension"),
        Some(&Some(yuan("66")))
    );
    assert_eq!(yi_line.texts.get("remark"), Some(&"备注乙".to_string()));
}

/// 按姓名认不出人的行整批被拒（找不到、同名多人、姓名没填）：一次把有问题的行都列出来，
/// 什么都不写。
#[test]
fn a_sheet_file_with_unrecognizable_names_is_rejected_whole() {
    let f = Fixture::new("sheet_names");
    let jia = f.employee_in("T0001", "测试甲");
    // 两个同名的人：单靠姓名认不出是哪一位
    f.employee_in("T0002", "同名乙");
    f.employee_in("T0003", "同名乙");
    f.period();

    let path = f.path().join("names.xlsx");
    // 这份文件只有 4 列：序号、姓名、考勤扣款、备注（表头里有姓名列就够认人）
    sheet_workbook(
        &path,
        &["序号", "姓名", "考勤扣款", "备注"],
        &[
            &["1", "测试甲", "100", ""],
            &["2", "测试无", "50", ""],
            &["3", "同名乙", "60", ""],
            &["4", "", "70", ""],
        ],
    );
    let error = f
        .service
        .preview_sheet_import(pay(MONTH), &path)
        .expect_err("有认不出人的行，整批被拒");
    let issues = issues_of(error);
    assert!(
        issues
            .iter()
            .all(|(field, _)| field == &Some("name_column")),
        "{issues:?}"
    );
    let texts: Vec<&str> = issues.iter().map(|(_, text)| text.as_str()).collect();
    assert!(
        texts
            .iter()
            .any(|text| text.contains("第 3 行") && text.contains("找不到叫「测试无」")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("第 4 行") && text.contains("有 2 人")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("第 5 行") && text.contains("姓名没有填")),
        "{texts:?}"
    );
    assert_eq!(issues.len(), 3, "一次把有问题的行都列出来：{texts:?}");

    // 什么都不写：甲的格子里没有数
    let view = f.service.payroll(pay(MONTH)).expect("取页面");
    let jia_line = view
        .lines
        .iter()
        .find(|line| line.employee_id == jia)
        .expect("甲在名单里");
    assert!(jia_line.amounts.values().all(|value| value.is_none()));
}

/// 空格子不算改动：文件里没有数的格不清掉库里已有的数。
#[test]
fn a_sheet_file_does_not_clear_cells_that_are_blank_in_the_file() {
    let f = Fixture::new("sheet_blank");
    let jia = f.employee_in("T0001", "测试甲");
    f.period();
    // 甲的考勤扣款已经有数
    f.service
        .set_entries(
            pay(MONTH),
            &[hr_app::pay::view::EntryChange {
                employee: jia,
                item_code: "attendance_deduction".to_string(),
                amount_text: Some("150".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("先录一格");

    let path = f.path().join("blank.xlsx");
    sheet_workbook(
        &path,
        &SHEET_HEADERS,
        &[&["1", "测试甲", "综合部", "", "200", "", "", "", "", "", ""]],
    );
    let preview = f
        .service
        .preview_sheet_import(pay(MONTH), &path)
        .expect("预览");
    assert_eq!(
        preview.changes.len(),
        1,
        "只有考勤扣款一格：{:?}",
        preview.cells
    );

    f.service
        .set_entries(pay(MONTH), &preview.changes, EntrySource::Imported)
        .expect("写入");
    let view = f.service.payroll(pay(MONTH)).expect("取页面");
    let line = view
        .lines
        .iter()
        .find(|line| line.employee_id == jia)
        .expect("甲在名单里");
    assert_eq!(
        line.amounts.get("attendance_deduction"),
        Some(&Some(yuan("200")))
    );
    assert_eq!(line.amounts.len(), 1, "别的格子没有被清掉");
}

/// 工资表模板的预览也不让改已作废的月份：报和写入时同一句话（和 `preview_entries` 一致）。
#[test]
fn a_sheet_import_preview_refuses_a_voided_month() {
    let f = Fixture::new("sheet_voided");
    f.employee_in("T0001", "测试甲");
    f.period();
    f.service
        .void_period(pay(MONTH), "建错了月份")
        .expect("作废月份");

    let path = f.path().join("sheet.xlsx");
    sheet_workbook(
        &path,
        &SHEET_HEADERS,
        &[&["1", "测试甲", "", "", "100", "", "", "", "", "", ""]],
    );
    let error = f
        .service
        .preview_sheet_import(pay(MONTH), &path)
        .expect_err("已作废的月份连预览都被拒");
    let text = message_of(error);
    assert!(text.contains("已作废，不能再修改"), "{text}");
}

// ---------- 扣除记录 ----------

/// 扣除记录导入拒绝重叠：和库里已有的段重叠的行、项目不在字典里的行、金额为负的行
/// 都进预览的问题清单；确认导入什么都不做——备份也不做，库、留痕、日志都没有。
#[test]
fn a_deduction_import_refuses_overlaps_and_writes_nothing_on_errors() {
    let f = Fixture::new("deduct_reject");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    // 乙在 2026-03 到 2026-12 已经有一条住房贷款利息
    f.deduction_in(yi, "housing_loan", "2026-03", Some("2026-12"), "1,000.00");
    let before_count = f.deduction_count();
    let backups_before = f.service.backups().expect("看备份").len();

    let path = f.path().join("deduct.xlsx");
    deduction_workbook(
        &path,
        &[
            // 新增：甲的子女教育
            &[
                "T0001",
                "测试甲",
                "子女教育",
                "2000",
                "2027-01",
                "2027-12",
                "",
            ],
            // 重叠：乙的新一段从中间伸进已有的 2026-03..2026-12
            &[
                "T0002",
                "测试乙",
                "住房贷款利息",
                "1500",
                "2026-06",
                "2027-05",
                "",
            ],
            // 项目不在字典里
            &["T0001", "测试甲", "买卖时间", "500", "2027-01", "", ""],
            // 金额是负数
            &["T0001", "测试甲", "子女教育", "-5", "2027-02", "", ""],
        ],
    );
    let preview = f.service.preview_deduction_import(&path).expect("预览");
    assert_eq!(preview.file_name, "deduct.xlsx");
    assert_eq!(preview.sheet, "扣除记录");
    assert_eq!(preview.rows, 4);
    assert_eq!(preview.to_insert, 1, "只有第一行能新增");
    assert_eq!((preview.to_update, preview.to_skip), (0, 0));
    assert!(preview.has_errors);
    assert_eq!(preview.problems.len(), 3, "{:?}", preview.problems);
    let texts: Vec<&str> = preview
        .problems
        .iter()
        .map(|(_, text)| text.as_str())
        .collect();
    assert!(
        texts[0].contains("重叠") && texts[0].contains("2026-06") && texts[0].contains("2027-05"),
        "{texts:?}"
    );
    assert!(
        texts[1].contains("「买卖时间」不在「扣除项目」字典里"),
        "{texts:?}"
    );
    assert!(texts[2].contains("每月金额不能是负数"), "{texts:?}");
    // 问题按 Excel 行号给（表头在第 1 行，数据行的行号是 2～5）
    assert_eq!(
        preview
            .problems
            .iter()
            .map(|(row, _)| *row)
            .collect::<Vec<_>>(),
        vec![3, 4, 5]
    );

    let error = f
        .service
        .apply_deduction_import(&path)
        .expect_err("有问题的行，导入被拒");
    assert_eq!(
        message_of(error),
        "还有 3 行有问题没有解决，解决之后才能导入"
    );
    assert_eq!(f.deduction_count(), before_count, "库一条都没动");
    assert_eq!(
        f.service.backups().expect("看备份").len(),
        backups_before,
        "没有做备份"
    );
    assert_eq!(f.trace_counts(), (0, 0), "没有留痕");
    assert!(
        f.audit(codes::audit::IMPORT, codes::entity::TAX_DEDUCTION)
            .is_empty(),
        "没有日志"
    );
    assert_eq!(f.deduction_shape(jia, "child_education"), Vec::new());
}

/// 确认导入扣除记录：先备份再写入；同一文件里同一人同项目同起始的两行是"新增 + 修改"；
/// 和库里一模一样的行跳过；每一行走和手工保存相同的规矩（不重叠、字典检查在主体里）；
/// 原始值留痕、记导入日志。
#[test]
fn apply_deduction_import_backs_up_links_and_logs() {
    let f = Fixture::new("deduct_apply");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    let bing = f.employee_in("T0003", "测试丙");
    // 乙的这段和文件里第三行一模一样（金额 1,000.00、2026-03..2026-12）→ 跳过
    f.deduction_in(yi, "housing_loan", "2026-03", Some("2026-12"), "1,000.00");

    let path = f.path().join("deduct.xlsx");
    deduction_workbook(
        &path,
        &[
            // 新增：甲的子女教育，2027-01..2027-12
            &[
                "T0001",
                "测试甲",
                "子女教育",
                "2000",
                "2027-01",
                "2027-12",
                "首套",
            ],
            // 修改：同人同项目同起始，覆盖金额、截止（清掉）、说明
            &[
                "T0001",
                "测试甲",
                "子女教育",
                "2500",
                "2027-01",
                "",
                "改为一直有效",
            ],
            // 跳过：和库里一模一样
            &[
                "T0002",
                "测试乙",
                "住房贷款利息",
                "1000",
                "2026-03",
                "2026-12",
                "",
            ],
            // 新增：丙的继续教育，2027-03 起一直有效
            &["T0003", "测试丙", "继续教育", "300", "2027-03", "", ""],
        ],
    );
    let result = f.service.apply_deduction_import(&path).expect("导入");
    assert_eq!(
        (result.inserted, result.updated, result.skipped),
        (2, 1, 1),
        "预览的计数和写入一致"
    );
    assert!(result.backup.is_file(), "{}", result.backup.display());
    assert!(
        result
            .backup
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("before-import-")),
        "{}",
        result.backup.display()
    );
    assert_ne!(result.batch_id, 0, "批次号回填");

    // 写进去的每一段：金额、截止、说明都和文件一致（修改的那段截止被清掉）
    assert_eq!(
        f.deduction_shape(jia, "child_education"),
        vec![(String::from("2027-01"), None, yuan("2500"))],
        "第 1 行新增、第 2 行把它改成一直有效"
    );
    assert_eq!(
        f.deduction_shape(yi, "housing_loan"),
        vec![(
            String::from("2026-03"),
            Some(String::from("2026-12")),
            yuan("1,000.00")
        )],
        "一模一样的行跳过，库里还是原来那条"
    );
    assert_eq!(
        f.deduction_shape(bing, "continuing_education"),
        vec![(String::from("2027-03"), None, yuan("300"))]
    );

    // 每一行的原始值留痕
    f.raw(|conn| {
        let rows = repo::system::import_rows(conn, result.batch_id).expect("读留痕");
        assert_eq!(rows.len(), 4);
        let statuses: Vec<&str> = rows.iter().map(|row| row.status.as_str()).collect();
        assert_eq!(statuses, ["inserted", "updated", "skipped", "inserted"]);
        assert_eq!(rows[0].sheet, "扣除记录");
        assert!(
            rows[0].raw_json.contains("子女教育"),
            "{}",
            rows[0].raw_json
        );
    });

    // 导入日志：类型 import、对象 tax_deduction、编号是批次号；摘要不写金额
    let entries = f.audit(codes::audit::IMPORT, codes::entity::TAX_DEDUCTION);
    assert_eq!(entries.len(), 1, "一条导入日志");
    assert_eq!(entries[0].actor, BY);
    assert_eq!(
        entries[0].entity_id,
        result.batch_id.to_string(),
        "编号是批次号"
    );
    let summary = &entries[0].summary;
    assert!(
        summary.contains("导入扣除记录：新增 2 条、修改 1 条、跳过 1 条"),
        "{summary}"
    );
    assert!(summary.contains("文件 deduct.xlsx"), "{summary}");
    assert!(summary.contains("导入前的数据备份在"), "{summary}");
    // 金额只在"说明 + 文件名"这一段里查。摘要末尾是备份文件的路径，路径里有测试目录名（带进程号）
    // 和备份文件名里的时间戳，会出现和金额碰巧相同的数字串（进程号 25000 里的 "2500"、20:10:00 的
    // "1000"），连路径一起查会把没写金额的日志判成写了，而且只在个别进程号、个别时刻才失败。
    let wording = summary
        .split_once("导入前的数据备份在")
        .map_or(summary.as_str(), |(before_path, _)| before_path);
    for amount in ["2000", "2500", "1000", "300", "1,000.00"] {
        assert!(!wording.contains(amount), "日志不写金额：{summary}");
    }
    // 手工保存的同一主体自己也记了逐条的日志（登记、修改），这是共用主体的副证
    let register = f.audit(codes::audit::REGISTER, codes::entity::TAX_DEDUCTION);
    let modify = f.audit(codes::audit::MODIFY, codes::entity::TAX_DEDUCTION);
    assert_eq!(register.len(), 2, "新增的两条各记一条登记日志");
    assert_eq!(modify.len(), 1, "修改的一条记一条修改日志");
}

/// 库里已有的段会被覆盖成文件里的数（同人同项目同起始是修改）：金额、截止、说明三项
/// 都按文件覆盖，起始月和归属的人不变。
#[test]
fn a_deduction_import_updates_the_existing_segment_in_place() {
    let f = Fixture::new("deduct_update");
    let yi = f.employee_in("T0002", "测试乙");
    f.deduction_in(yi, "housing_loan", "2026-03", Some("2026-12"), "1,000.00");

    let path = f.path().join("update.xlsx");
    deduction_workbook(
        &path,
        &[&[
            "T0002",
            "测试乙",
            "住房贷款利息",
            "1,200.00",
            "2026-03",
            "2027-02",
            "调额",
        ]],
    );
    let preview = f.service.preview_deduction_import(&path).expect("预览");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (0, 1, 0)
    );
    assert!(!preview.has_errors, "{:?}", preview.problems);

    let result = f.service.apply_deduction_import(&path).expect("导入");
    assert_eq!((result.inserted, result.updated, result.skipped), (0, 1, 0));
    assert_eq!(
        f.deduction_shape(yi, "housing_loan"),
        vec![(
            String::from("2026-03"),
            Some(String::from("2027-02")),
            yuan("1,200.00")
        )],
        "起始月不变，金额、截止、说明按文件覆盖"
    );
    assert_eq!(f.deduction_count(), 1, "还是原来那一条，不是新插了一条");
}

/// 同一文件里两行首尾相接不算重叠（一条截止在 2026-12、另一条自 2027-01 起）：
/// 预览没有问题，两段都写进去。
#[test]
fn a_deduction_import_allows_touching_segments() {
    let f = Fixture::new("deduct_touch");
    let jia = f.employee_in("T0001", "测试甲");

    let path = f.path().join("touch.xlsx");
    deduction_workbook(
        &path,
        &[
            &[
                "T0001",
                "测试甲",
                "子女教育",
                "2000",
                "2026-01",
                "2026-12",
                "",
            ],
            &["T0001", "测试甲", "子女教育", "2500", "2027-01", "", ""],
        ],
    );
    let preview = f.service.preview_deduction_import(&path).expect("预览");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (2, 0, 0),
        "首尾相接不算重叠：{:?}",
        preview.problems
    );
    assert!(!preview.has_errors);

    let result = f.service.apply_deduction_import(&path).expect("导入");
    assert_eq!((result.inserted, result.updated, result.skipped), (2, 0, 0));
    assert_eq!(
        f.deduction_shape(jia, "child_education"),
        vec![
            (
                String::from("2026-01"),
                Some(String::from("2026-12")),
                yuan("2000")
            ),
            (String::from("2027-01"), None, yuan("2500")),
        ]
    );
}

// ---------- 评审回改的回归用例 ----------

/// 登记全部有参考值的工资规则（各一版默认值）：封账前的检查要干跑一遍算薪，
/// 缺参数整月算不出来就封不了账（同一期 `pay_tax_check.rs` 的做法）。
fn register_default_pay_rules(f: &Fixture) {
    f.raw(|conn| {
        for spec in hr_domain::pay_rule::RULES {
            if let Some(value) = hr_domain::pay_rule::default_value(spec.key)
                && !value.is_empty()
            {
                let mut rule = PayRule {
                    id: PayRuleId(0),
                    rule_key: spec.key.to_string(),
                    effective_from: YearMonth::parse("2015-01").expect("测试年月有效"),
                    value_text: value.to_string(),
                    note: String::new(),
                    voided: false,
                };
                repo::pay::insert_pay_rule(conn, &mut rule, AT, BY).expect("写规则");
            }
        }
    });
}

/// 同一文件里"把一段改短 + 紧挨着新增一段 + 再写一遍改短后的样子"：
/// 预览不误报重叠、第三行按改过的那段判成跳过（计数 1/1/1）；写入后计数一致、两段都在。
/// 这是预览工作集的回归用例：修改的一段必须在工作集里原地替换——只 push 不换的话，
/// 新旧两段并存，后面的行 find 同起始拿到旧段、重叠检查拿旧段（一直有效的那份）误报。
#[test]
fn a_deduction_import_updates_then_adds_a_touching_segment_in_one_file() {
    let f = Fixture::new("deduct_shorten");
    let yi = f.employee_in("T0002", "测试乙");
    f.deduction_in(yi, "housing_loan", "2027-01", None, "1,000.00");

    let path = f.path().join("shorten.xlsx");
    deduction_workbook(
        &path,
        &[
            // 修改：把一直有效的一段截止到 2027-06
            &[
                "T0002",
                "测试乙",
                "住房贷款利息",
                "1,000.00",
                "2027-01",
                "2027-06",
                "",
            ],
            // 新增：紧挨着的一段（对旧的那份"一直有效"是重叠，对改短后的不是）
            &[
                "T0002",
                "测试乙",
                "住房贷款利息",
                "1,200.00",
                "2027-07",
                "",
                "",
            ],
            // 和第 1 行改完的样子一模一样：按改过的那段判成跳过
            &[
                "T0002",
                "测试乙",
                "住房贷款利息",
                "1,000.00",
                "2027-01",
                "2027-06",
                "",
            ],
        ],
    );
    let preview = f.service.preview_deduction_import(&path).expect("预览");
    assert_eq!(
        (preview.to_insert, preview.to_update, preview.to_skip),
        (1, 1, 1),
        "第 1 行修改、第 2 行新增、第 3 行和改完的一样跳过：{:?}",
        preview.problems
    );
    assert!(
        !preview.has_errors,
        "改短后紧挨着的新增一段不报重叠：{:?}",
        preview.problems
    );

    let result = f.service.apply_deduction_import(&path).expect("导入");
    assert_eq!(
        (result.inserted, result.updated, result.skipped),
        (preview.to_insert, preview.to_update, preview.to_skip),
        "写入的计数和预览一致"
    );
    assert_eq!(
        f.deduction_shape(yi, "housing_loan"),
        vec![
            (
                String::from("2027-01"),
                Some(String::from("2027-06")),
                yuan("1,000.00")
            ),
            (String::from("2027-07"), None, yuan("1,200.00")),
        ]
    );
}

/// 预览也不让看已封账、已作废的月份（存储与服务分册 4.0 的表：`preview_agent_tax_import`
/// 读到已封账就报错）。已封账那条真封一次账：登记默认参数让整月算得出来，
/// 封账说明非空放过"没录扣缴端税额"。
#[test]
fn the_agent_tax_preview_refuses_closed_and_voided_months() {
    // 已作废：预览被拒
    {
        let f = Fixture::new("preview_voided");
        f.employee_in("T0001", "测试甲");
        f.period();
        f.service
            .void_period(pay(MONTH), "建重复了")
            .expect("作废月份");
        let path = f.path().join("voided.xlsx");
        agent_workbook(&path, &[("T0001", "测试甲", "100")]);
        let error = f
            .service
            .preview_agent_tax_import(pay(MONTH), &path)
            .expect_err("已作废的月份预览被拒");
        let text = message_of(error);
        assert!(text.contains("已作废，不能再修改"), "{text}");
    }
    // 已封账：真封一次账，预览报同一句封账提示
    {
        let f = Fixture::new("preview_closed");
        // 干跑算薪要参数和薪酬标准；名单里的两个人都得有一段标准，少一个人都算不出来
        register_default_pay_rules(&f);
        let jia = f.employee_in("T0001", "测试甲");
        f.standard_in(jia, PayMethod::Annual, "2015-07", "150,000.00");
        let yi = f.employee_in("T0002", "测试乙");
        f.standard_in(yi, PayMethod::Annual, "2015-07", "120,000.00");
        f.period();
        f.service.calculate_payroll(pay(MONTH)).expect("计算");
        f.service
            .close_period(
                pay(MONTH),
                day("2027-02-10"),
                "对账：历史数据没有扣缴端税额",
            )
            .expect("封账");
        let path = f.path().join("closed.xlsx");
        agent_workbook(&path, &[("T0002", "测试乙", "100")]);
        let error = f
            .service
            .preview_agent_tax_import(pay(MONTH), &path)
            .expect_err("已封账的月份预览被拒");
        let text = message_of(error);
        assert!(text.contains("已于") && text.contains("封账"), "{text}");
    }
}

/// 同一税款所属期两笔（2026-12 的工资 2027-01-05 发、2027-01 的工资 2027-01-25 发，
/// 税款所属期都是 2027-01）：扣缴端的数录在后一笔上，前一笔上预览、写入都被拒
/// 且备份不做（预检在备份之前）；后一笔上能导入。跨年的那一个月也在这条用例里。
#[test]
fn agent_tax_import_belongs_to_the_last_sheet_of_its_tax_period() {
    let f = Fixture::new("two_sheets");
    let jia = f.employee_in("T0001", "测试甲");
    f.service
        .create_period(pay("2026-12"), day("2027-01-05"), None)
        .expect("建 2026-12");
    let later = f
        .service
        .create_period(pay("2027-01"), day("2027-01-25"), None)
        .expect("建 2027-01");

    let path = f.path().join("two_sheets.xlsx");
    agent_workbook(&path, &[("T0001", "测试甲", "100")]);
    let backups_before = f.service.backups().expect("看备份").len();

    let error = f
        .service
        .preview_agent_tax_import(pay("2026-12"), &path)
        .expect_err("前一笔上预览被拒");
    let text = message_of(error);
    assert!(text.contains("要录在后一笔 2027-01 上"), "{text}");
    let error = f
        .service
        .apply_agent_tax_import(pay("2026-12"), &path)
        .expect_err("前一笔上写入被拒");
    assert!(message_of(error).contains("要录在后一笔 2027-01 上"));
    assert_eq!(
        f.service.backups().expect("看备份").len(),
        backups_before,
        "被拒的导入没有做备份"
    );
    assert_eq!(f.trace_counts(), (0, 0), "没有留痕");
    assert_eq!(
        f.member_agent_tax(later.id, jia),
        (None, true),
        "谁的名单行都没有写"
    );

    // 后一笔上是最后一笔：能导入
    let written = f
        .service
        .apply_agent_tax_import(pay("2027-01"), &path)
        .expect("后一笔导入");
    assert_eq!(written, 1);
    assert_eq!(f.member_agent_tax(later.id, jia), (Some(yuan("100")), true));
}

/// 「代扣医疗」合并列的双算防护：这个人「大病医疗（固定金额）」那一格已经有数、
/// 文件又给了合并列时，**整个预览被拒**（AppError::Issues，field = `merged_medical`），
/// 不给可以交给 `set_entries` 的改动清单——这道检查只在预览里，`set_entries` 的写入校验
/// 不认它，只标格子的话 changes 照样能写进去。大病本来没有数的人不在问题清单里
/// （他的合并数照常可导，只是在这个文件里陪着一整批被拒）。写入的语义不变（大病不动），
/// 拦的是会算错钱的那一种组合。
#[test]
fn a_merged_medical_column_refuses_to_double_an_existing_critical_illness_cell() {
    let f = Fixture::new("sheet_medical");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    f.period();
    // 甲的大病医疗那一格先有数（手工项，走 set_entries 录一格）
    f.service
        .set_entries(
            pay(MONTH),
            &[hr_app::pay::view::EntryChange {
                employee: jia,
                item_code: "social_critical_illness".to_string(),
                amount_text: Some("15".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("先录一格大病医疗");

    let path = f.path().join("medical.xlsx");
    // 甲的合并数 103.40（基本险 88.40 + 大病 15.00）；乙的大病本来没有数
    sheet_workbook(
        &path,
        &SHEET_HEADERS,
        &[
            &["1", "测试甲", "", "", "", "", "", "103.40", "", "", ""],
            &["2", "测试乙", "", "", "", "", "", "88.40", "", "", ""],
        ],
    );
    let error = f
        .service
        .preview_sheet_import(pay(MONTH), &path)
        .expect_err("有双算组合，整批被拒");
    let issues = issues_of(error);
    assert_eq!(issues.len(), 1, "只有甲一条问题：{issues:?}");
    let (field, message) = &issues[0];
    assert_eq!(*field, Some("merged_medical"), "{issues:?}");
    assert!(message.contains("测试甲（T0001）"), "{message}");
    assert!(
        message.contains("「代扣医疗」") && message.contains("大病医疗"),
        "{message}"
    );
    assert!(
        message.contains("15.00"),
        "说出大病那一格现在的数：{message}"
    );
    // 大病本来没有数的乙不在问题清单里
    assert!(!message.contains("测试乙"), "{message}");

    // 真的没写：甲的代扣医疗没有数、大病医疗那一格还是 15，乙什么都没有
    let view = f.service.payroll(pay(MONTH)).expect("取页面");
    let jia_line = view
        .lines
        .iter()
        .find(|line| line.employee_id == jia)
        .expect("甲在名单里");
    assert!(
        !jia_line.amounts.contains_key("social_medical"),
        "被拒的导入没有把合并数写进代扣医疗基本险"
    );
    assert_eq!(
        jia_line.amounts.get("social_critical_illness"),
        Some(&Some(yuan("15"))),
        "大病医疗那一格还是原来的数"
    );
    let yi_line = view
        .lines
        .iter()
        .find(|line| line.employee_id == yi)
        .expect("乙在名单里");
    assert!(
        !yi_line.amounts.contains_key("social_medical"),
        "整批被拒，乙的行也没有写"
    );
}

/// 大病医疗那一格是 0 或没有数时，合并数原样进「代扣医疗基本险」不会双算，不拦：
/// 预览照给、导入照写（和"大病本来没有数"的第一条场景合在这条里补上 0 的边界）。
#[test]
fn a_merged_medical_column_writes_when_critical_illness_is_zero_or_absent() {
    let f = Fixture::new("sheet_medical_zero");
    let jia = f.employee_in("T0001", "测试甲");
    let yi = f.employee_in("T0002", "测试乙");
    f.period();
    // 甲的大病医疗那一格先录成 0（显式写 0，不是空格）
    f.service
        .set_entries(
            pay(MONTH),
            &[hr_app::pay::view::EntryChange {
                employee: jia,
                item_code: "social_critical_illness".to_string(),
                amount_text: Some("0".to_string()),
                text: None,
            }],
            EntrySource::Single,
        )
        .expect("先录一格 0");

    let path = f.path().join("medical_zero.xlsx");
    sheet_workbook(
        &path,
        &SHEET_HEADERS,
        &[
            &["1", "测试甲", "", "", "", "", "", "103.40", "", "", ""],
            &["2", "测试乙", "", "", "", "", "", "88.40", "", "", ""],
        ],
    );
    let preview = f
        .service
        .preview_sheet_import(pay(MONTH), &path)
        .expect("大病是 0 或没有数时不拦");
    assert_eq!(preview.error_cells, 0, "{:?}", preview.cells);
    f.service
        .set_entries(pay(MONTH), &preview.changes, EntrySource::Imported)
        .expect("导入");
    let view = f.service.payroll(pay(MONTH)).expect("取页面");
    let jia_line = view
        .lines
        .iter()
        .find(|line| line.employee_id == jia)
        .expect("甲在名单里");
    assert_eq!(
        jia_line.amounts.get("social_medical"),
        Some(&Some(yuan("103.40")))
    );
    assert_eq!(
        jia_line.amounts.get("social_critical_illness"),
        Some(&Some(0))
    );
    let yi_line = view
        .lines
        .iter()
        .find(|line| line.employee_id == yi)
        .expect("乙在名单里");
    assert_eq!(
        yi_line.amounts.get("social_medical"),
        Some(&Some(yuan("88.40")))
    );
}
