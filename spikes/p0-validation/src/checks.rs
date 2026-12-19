//! 不依赖界面的自检项：Decimal 金额运算、SQLite 读写、Excel 导出与读回。
//!
//! 所有数据均为编造。金额在 Rust 侧一律用 [`Decimal`]，只在写入 Excel 单元格
//! （xlsx 的数值类型本身是双精度浮点）时才转换。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use calamine::{Data, Reader, Xlsx};
use rusqlite::{Connection, OptionalExtension, params};
use rust_decimal::prelude::{FromStr, ToPrimitive};
use rust_decimal::{Decimal, RoundingStrategy};
use rust_xlsxwriter::{Format, Workbook};

/// 单项自检结果。
#[derive(Debug, Clone)]
pub struct CheckResult {
    /// 自检项名称。
    pub name: &'static str,
    /// 是否通过。
    pub ok: bool,
    /// 结果说明：通过时记录关键数据，失败时记录原因。
    pub detail: String,
}

impl CheckResult {
    fn passed(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: true,
            detail: detail.into(),
        }
    }

    fn failed(name: &'static str, error: impl std::fmt::Display) -> Self {
        Self {
            name,
            ok: false,
            detail: error.to_string(),
        }
    }
}

/// 金额入库口径：Decimal 元 → 整数分。
///
/// 必须显式指定"四舍五入"（远离零）：`rust_decimal` 默认是银行家舍入（五成双），
/// 直接调用 `round()` 会把 1.005 元算成 100 分而不是 101 分。
pub fn decimal_to_cents(value: Decimal) -> Option<i64> {
    (value * Decimal::from(100))
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
        .to_i64()
}

/// 表单页入库的一行记录。
#[derive(Debug, Clone, PartialEq)]
pub struct FormRow {
    pub emp_no: String,
    pub name: String,
    /// 基本工资，单位：分。
    pub base_pay_cents: i64,
    pub dept: String,
    /// 入职日期，`YYYY-MM-DD`。
    pub hire_date: String,
}

fn db_path(out_dir: &Path) -> PathBuf {
    out_dir.join("p0-check.db")
}

/// 打开（必要时创建）验证用数据库，并保证表结构存在。
pub fn open_db(out_dir: &Path) -> Result<Connection> {
    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("创建目录 {} 失败", out_dir.display()))?;
    let conn = Connection::open(db_path(out_dir))
        .with_context(|| format!("打开数据库 {} 失败", db_path(out_dir).display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .context("设置 journal_mode = WAL 失败")?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .context("开启外键约束失败")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS form_row (
            id              INTEGER PRIMARY KEY,
            emp_no          TEXT    NOT NULL UNIQUE,
            name            TEXT    NOT NULL,
            base_pay_cents  INTEGER NOT NULL,
            dept            TEXT    NOT NULL,
            hire_date       TEXT    NOT NULL
        );
        CREATE TABLE IF NOT EXISTS payroll_check (
            id            INTEGER PRIMARY KEY,
            emp_no        TEXT    NOT NULL,
            name          TEXT    NOT NULL,
            amount_cents  INTEGER NOT NULL
        );",
    )
    .context("建表失败")?;
    Ok(conn)
}

/// 新增或更新一行表单记录（按工号 upsert，不做删除）。
pub fn upsert_form_row(out_dir: &Path, row: &FormRow) -> Result<()> {
    let conn = open_db(out_dir)?;
    conn.execute(
        "INSERT INTO form_row (emp_no, name, base_pay_cents, dept, hire_date)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(emp_no) DO UPDATE SET
             name           = excluded.name,
             base_pay_cents = excluded.base_pay_cents,
             dept           = excluded.dept,
             hire_date      = excluded.hire_date",
        params![
            row.emp_no,
            row.name,
            row.base_pay_cents,
            row.dept,
            row.hire_date
        ],
    )
    .context("写入表单记录失败")?;
    Ok(())
}

/// 读取全部表单记录（按录入先后）。
pub fn load_form_rows(out_dir: &Path) -> Result<Vec<FormRow>> {
    let conn = open_db(out_dir)?;
    let mut stmt = conn.prepare(
        "SELECT emp_no, name, base_pay_cents, dept, hire_date FROM form_row ORDER BY id",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok(FormRow {
                emp_no: row.get(0)?,
                name: row.get(1)?,
                base_pay_cents: row.get(2)?,
                dept: row.get(3)?,
                hire_date: row.get(4)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("读取表单记录失败")?;
    Ok(rows)
}

/// 按工号查一条表单记录，用于校验界面 → 数据库的链路。
pub fn find_form_row(out_dir: &Path, emp_no: &str) -> Result<Option<FormRow>> {
    let conn = open_db(out_dir)?;
    let row = conn
        .query_row(
            "SELECT emp_no, name, base_pay_cents, dept, hire_date FROM form_row WHERE emp_no = ?1",
            params![emp_no],
            |row| {
                Ok(FormRow {
                    emp_no: row.get(0)?,
                    name: row.get(1)?,
                    base_pay_cents: row.get(2)?,
                    dept: row.get(3)?,
                    hire_date: row.get(4)?,
                })
            },
        )
        .optional()
        .context("查询表单记录失败")?;
    Ok(row)
}

fn check_decimal() -> CheckResult {
    const NAME: &str = "Decimal 金额运算";
    let run = || -> Result<String> {
        // 0.1 累加 10 次：f64 得到 0.9999999999999999，Decimal 得到精确的 1。
        let tenth = Decimal::from_str("0.1")?;
        let mut float_sum = 0.0_f64;
        let mut decimal_sum = Decimal::ZERO;
        for _ in 0..10 {
            float_sum += 0.1;
            decimal_sum += tenth;
        }
        if decimal_sum != Decimal::ONE {
            bail!("Decimal 累加 10 次 0.1 得到 {decimal_sum}，应为 1");
        }

        // 社保示例：基数 8500.50 元，个人 8%、单位 16%，保留 2 位小数。
        let base = Decimal::from_str("8500.50")?;
        let personal = (base * Decimal::from_str("0.08")?).round_dp(2);
        let employer = (base * Decimal::from_str("0.16")?).round_dp(2);
        if personal != Decimal::from_str("680.04")? || employer != Decimal::from_str("1360.08")? {
            bail!("社保示例结果异常：个人 {personal}，单位 {employer}");
        }

        // 舍入陷阱：默认的银行家舍入与显式四舍五入的差别。
        let half = Decimal::from_str("1.005")?;
        let banker = half.round_dp(2);
        let away = half.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
        let cents = decimal_to_cents(base).context("8500.50 元转分失败")?;
        if cents != 850_050 || decimal_to_cents(half) != Some(101) {
            bail!("转分结果异常：{cents}");
        }
        Ok(format!(
            "0.1 累加 10 次：f64 = {float_sum}（≠ 1），Decimal = {decimal_sum}（精确）；\
             社保示例：{base} × 8% = {personal}，× 16% = {employer}；\
             1.005 默认舍入 = {banker}（五成双），四舍五入 = {away}；\
             {base} 元入库为 {cents} 分"
        ))
    };
    run()
        .map(|detail| CheckResult::passed(NAME, detail))
        .unwrap_or_else(|error| CheckResult::failed(NAME, error))
}

/// SQLite 自检：事务内写入 1 万行并汇总，校验与逐行累加一致。
pub fn check_sqlite(out_dir: &Path) -> CheckResult {
    const NAME: &str = "SQLite 读写";
    const ROWS: i64 = 10_000;
    let run = || -> Result<String> {
        let mut conn = open_db(out_dir)?;
        let version: String = conn.query_row("SELECT sqlite_version()", [], |row| row.get(0))?;

        let started = Instant::now();
        let tx = conn.transaction()?;
        {
            let mut stmt =
                tx.prepare("INSERT OR REPLACE INTO payroll_check (id, emp_no, name, amount_cents) VALUES (?1, ?2, ?3, ?4)")?;
            for i in 0..ROWS {
                stmt.execute(params![
                    i,
                    format!("E{i:05}"),
                    format!("测试员工{i}"),
                    300_000 + i * 7
                ])?;
            }
        }
        tx.commit()?;
        let write_ms = started.elapsed().as_millis();

        let started = Instant::now();
        let (count, sum): (i64, Option<i64>) = conn.query_row(
            "SELECT COUNT(*), SUM(amount_cents) FROM payroll_check",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let read_ms = started.elapsed().as_millis();

        let expected: i64 = (0..ROWS).map(|i| 300_000 + i * 7).sum();
        if count != ROWS || sum != Some(expected) {
            bail!("汇总不一致：count = {count}，sum = {sum:?}，期望 {ROWS} 行 / {expected} 分");
        }
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            bail!("integrity_check = {integrity}");
        }
        Ok(format!(
            "SQLite {version}；事务内写入 {ROWS} 行 {write_ms} ms，COUNT + SUM {read_ms} ms，\
             合计 {expected} 分与逐行累加一致；integrity_check = {integrity}；文件 {}",
            db_path(out_dir).display()
        ))
    };
    run()
        .map(|detail| CheckResult::passed(NAME, detail))
        .unwrap_or_else(|error| CheckResult::failed(NAME, error))
}

/// 导出用的 Excel 列数（工资表：工号、姓名、部门、基本工资、养老金个人、实发）。
const EXCEL_COLUMNS: [&str; 6] = ["工号", "姓名", "部门", "基本工资", "养老金个人", "实发"];
const EXCEL_ROWS: usize = 100;

fn export_path(out_dir: &Path) -> PathBuf {
    out_dir.join("工资表导出测试.xlsx")
}

/// Excel 自检：导出带中文表头的工资表，再用 calamine 读回逐项比对。
pub fn check_excel(out_dir: &Path) -> CheckResult {
    const NAME: &str = "Excel 导出与读回";
    let run = || -> Result<String> {
        std::fs::create_dir_all(out_dir)
            .with_context(|| format!("创建目录 {} 失败", out_dir.display()))?;
        let path = export_path(out_dir);

        // --- 导出：rust_xlsxwriter ---
        let started = Instant::now();
        let mut workbook = Workbook::new();
        let header = Format::new().set_bold();
        let money = Format::new().set_num_format("#,##0.00");
        let sheet = workbook.add_worksheet();
        sheet.set_name("工资表")?;
        let last_col = (EXCEL_COLUMNS.len() - 1) as u16;
        for (col, title) in EXCEL_COLUMNS.iter().enumerate() {
            sheet.write_string(0, col as u16, *title)?;
        }
        sheet.set_range_format(0, 0, 0, last_col, &header)?;
        // 金额三列：基本工资、养老金个人、实发
        for col in 3..=5_u16 {
            sheet.set_column_format(col, &money)?;
        }
        let departments = ["财务部", "人事部", "生产部", "销售部"];
        let mut expected_net = Decimal::ZERO;
        for i in 0..EXCEL_ROWS {
            let row = (i + 1) as u32;
            let base = Decimal::new(8000 + (i % 7) as i64 * 137, 0) + Decimal::from_str("0.5")?;
            let pension = (base * Decimal::from_str("0.08")?)
                .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
            let net = base - pension;
            if i == 0 {
                expected_net = net;
            }
            sheet.write_string(row, 0, format!("E{i:05}"))?;
            sheet.write_string(row, 1, format!("测试员工{i}"))?;
            sheet.write_string(row, 2, departments[i % departments.len()])?;
            sheet.write_number(row, 3, f64::try_from(base)?)?;
            sheet.write_number(row, 4, f64::try_from(pension)?)?;
            sheet.write_number(row, 5, f64::try_from(net)?)?;
        }
        workbook.save(&path)?;
        let export_ms = started.elapsed().as_millis();

        // --- 读回：calamine ---
        let started = Instant::now();
        let mut reader: Xlsx<_> = calamine::open_workbook(&path)
            .with_context(|| format!("打开 {} 失败", path.display()))?;
        let range = reader.worksheet_range("工资表")?;
        let rows: Vec<Vec<Data>> = range.rows().map(|row| row.to_vec()).collect();
        let read_ms = started.elapsed().as_millis();

        if rows.len() != EXCEL_ROWS + 1 {
            bail!("读回行数 = {}，期望 {}", rows.len(), EXCEL_ROWS + 1);
        }
        let header: Vec<String> = rows[0].iter().map(|cell| cell.to_string()).collect();
        if header != EXCEL_COLUMNS {
            bail!("读回表头异常：{header:?}");
        }
        let first = &rows[1];
        if first[1] != Data::String("测试员工0".to_string())
            || first[2] != Data::String("财务部".to_string())
        {
            bail!("读回中文单元格异常：{first:?}");
        }
        let Data::Float(net) = first[5] else {
            bail!("读回实发列不是数值：{:?}", first[5]);
        };
        let net_decimal = Decimal::from_str(&format!("{net:.2}"))?;
        if net_decimal != expected_net {
            bail!("读回实发 = {net_decimal}，期望 {expected_net}");
        }
        Ok(format!(
            "导出 {} 行 × {} 列（含中文表头与部门、金额格式 #,##0.00）{export_ms} ms，读回校验 {read_ms} ms；\
             首行实发 {expected_net} 元与计算一致；文件 {}",
            EXCEL_ROWS,
            EXCEL_COLUMNS.len(),
            path.display()
        ))
    };
    run()
        .map(|detail| CheckResult::passed(NAME, detail))
        .unwrap_or_else(|error| CheckResult::failed(NAME, error))
}

/// 依次执行全部不依赖界面的自检项。
pub fn run_all(out_dir: &Path) -> Vec<CheckResult> {
    vec![check_decimal(), check_sqlite(out_dir), check_excel(out_dir)]
}

/// 把一组自检结果写成一行一条的文本报告。
pub fn render_report(results: &[CheckResult]) -> String {
    let mut report = String::new();
    for result in results {
        let tag = if result.ok { "通过" } else { "失败" };
        let _unused = writeln!(report, "[{tag}] {}: {}", result.name, result.detail);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cents_use_half_away_from_zero() {
        assert_eq!(
            decimal_to_cents(Decimal::from_str("1.005").unwrap()),
            Some(101)
        );
        assert_eq!(
            decimal_to_cents(Decimal::from_str("1.004").unwrap()),
            Some(100)
        );
        assert_eq!(
            decimal_to_cents(Decimal::from_str("-2.34").unwrap()),
            Some(-234)
        );
    }
}
