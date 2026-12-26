//! 可编辑表格里不依赖窗口的计算：把剪贴板文本切成一块、算粘贴的落点、算跳格的下一格。
//!
//! 从小验证（`spikes/p0-validation/src/editable.rs`，`docs/phase2-dev/grid-spike.md` 第九节）搬过来，
//! 去掉了里面的占位校验：正式代码里校验在服务层，组件只算"落在哪几格"，不判断内容对不对
//! （界面分册 3.1；小验证的 `parse_cents` / `check_cell` 口径和正式的不一样，不能搬）。
//! 这里全是纯函数，不碰窗口，单独测试。

use super::GridColumn;

/// 一格改动：第几行、第几列、使用者填的原文。原文没有去掉首尾空白，也没有换算，
/// 怎么理解它（金额、文字、合不合法）由页面交给服务层。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridChange {
    /// 第几行（从 0 数）。
    pub row: usize,
    /// 第几列（从 0 数，按列声明的顺序）。
    pub col: usize,
    /// 使用者填的原文。
    pub text: String,
}

/// 一块粘贴算好落点之后的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastePlan {
    /// 从哪一格起铺开。起点落在只读列上时已经挪到它右边第一个可编辑的列；
    /// 右边没有可编辑的列时，列号等于列数（这时一块全被丢弃）。
    pub anchor: (usize, usize),
    /// 这一块有几列（各行列数的最大值）。
    pub width: usize,
    /// 会写进的格，从上到下、从左到右。
    pub cells: Vec<GridChange>,
    /// 只读的格、越出右边界或底边的格：丢弃，不写。
    pub skipped: usize,
}

/// Excel 复制出来的文本（制表符分列、换行分行）切成一块。末尾的空行不算数据。
pub fn parse_block(text: &str) -> Vec<Vec<String>> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = normalized.trim_end_matches('\n');
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n')
        .map(|line| line.split('\t').map(str::to_string).collect())
        .collect()
}

/// 从 `anchor` 起把一块文字铺开，算出每一格的落点。
///
/// - 起点落在只读列上时，落到它右边第一个可编辑的列（按列的声明算）；
/// - 每一格再问一次 `writable(行, 列)`：整表只读、这一格所在的行不能编辑（本月不计发的人）都由它说了算；
///   不可写的格跳过，右边的格接着往右铺，不做挪动；
/// - 越出右边界、越出底边的部分丢弃，计入 `skipped`。
pub fn plan_paste(
    text: &str,
    anchor: (usize, usize),
    columns: &[GridColumn],
    row_count: usize,
    writable: impl Fn(usize, usize) -> bool,
) -> PastePlan {
    let block = parse_block(text);
    let column_count = columns.len();
    let start_col = (anchor.1.min(column_count)..column_count)
        .find(|&col| columns[col].editable)
        .unwrap_or(column_count);
    let mut plan = PastePlan {
        anchor: (anchor.0, start_col),
        width: block.iter().map(Vec::len).max().unwrap_or(0),
        cells: Vec::new(),
        skipped: 0,
    };
    for (row_offset, line) in block.iter().enumerate() {
        let row = anchor.0 + row_offset;
        if row >= row_count {
            // 越出底边：整行丢弃
            plan.skipped += line.len();
            continue;
        }
        for (col_offset, text) in line.iter().enumerate() {
            let col = start_col + col_offset;
            if col >= column_count || !writable(row, col) {
                // 越出右边界，或者这一格不可写
                plan.skipped += 1;
                continue;
            }
            plan.cells.push(GridChange {
                row,
                col,
                text: text.clone(),
            });
        }
    }
    plan
}

/// 从 (行, 列) 出发找下一个可编辑的格：先在同一行里找，行尾转到下一行（反向是上一行）的
/// 第一个（最后一个）可编辑的格；没有可编辑格的行（本月不计发的人）整行跳过。到头了返回 `None`。
pub fn next_editable(
    from: (usize, usize),
    forward: bool,
    column_count: usize,
    row_count: usize,
    writable: impl Fn(usize, usize) -> bool,
) -> Option<(usize, usize)> {
    let (row, col) = from;
    let col = col.min(column_count);
    // 同一行里：从这一格的下一格（反向是上一格）找到行尾（行首）
    let same_row = if forward {
        (col + 1..column_count).find(|&c| writable(row, c))
    } else {
        (0..col).rev().find(|&c| writable(row, c))
    };
    if let Some(col) = same_row {
        return Some((row, col));
    }
    // 后面的行（反向是前面的行）从行首（行尾）找；没有可编辑格的行整行跳过
    let rows: Vec<usize> = if forward {
        (row + 1..row_count).collect()
    } else {
        (0..row.min(row_count)).rev().collect()
    };
    for row in rows {
        let found = if forward {
            (0..column_count).find(|&c| writable(row, c))
        } else {
            (0..column_count).rev().find(|&c| writable(row, c))
        };
        if let Some(col) = found {
            return Some((row, col));
        }
    }
    None
}

/// 回车之后的落点：同一列往下（反向是往上）第一个可编辑的格，不能编辑的行跳过；到底了返回 `None`。
pub fn next_in_column(
    from: (usize, usize),
    down: bool,
    row_count: usize,
    writable: impl Fn(usize, usize) -> bool,
) -> Option<(usize, usize)> {
    let (row, col) = from;
    let rows: Vec<usize> = if down {
        (row + 1..row_count).collect()
    } else {
        (0..row.min(row_count)).rev().collect()
    };
    rows.into_iter()
        .map(|row| (row, col))
        .find(|&(row, col)| writable(row, col))
}

#[cfg(test)]
mod tests {
    //! 不依赖窗口：切块、落点、跳格。列的编排照小验证的样子（四列固定只读，中间夹着只读的公式列）。

    use super::*;

    fn column(key: &'static str, editable: bool) -> GridColumn {
        let column = GridColumn::new(key, key, 100.);
        if editable { column.editable() } else { column }
    }

    /// 7 列：0–1 只读，2、3 可编辑，4 只读（公式列），5、6 可编辑。
    fn columns() -> Vec<GridColumn> {
        vec![
            column("no", false),
            column("name", false),
            column("a", true),
            column("b", true),
            column("sum", false),
            column("c", true),
            column("d", true),
        ]
    }

    /// 全部可编辑的列都写得进。
    fn all_writable(row: usize, col: usize) -> bool {
        row < 5 && columns()[col].editable
    }

    #[test]
    fn excel_text_is_cut_into_a_block() {
        let block = parse_block("1\t2\t3\r\n4\t\t6\n\r\n");
        assert_eq!(block, vec![vec!["1", "2", "3"], vec!["4", "", "6"],]);
        assert!(parse_block("").is_empty());
        assert!(parse_block("\n\n").is_empty());
        // 一行没有制表符也是一块（一行一列）
        assert_eq!(parse_block("abc"), vec![vec!["abc"]]);
    }

    #[test]
    fn a_block_lands_from_the_anchor_and_only_writes_writable_cells() {
        let plan = plan_paste(
            "11\t22\t33\t44\n55\t66\t77\t88\n",
            (1, 2),
            &columns(),
            5,
            all_writable,
        );
        assert_eq!(plan.anchor, (1, 2));
        assert_eq!(plan.width, 4);
        // 两行的第 3 格都落在只读的 sum 列（第 4 列）上：跳过，不写；右边的格接着往右铺，不挪过来
        let cells: Vec<(usize, usize, &str)> = plan
            .cells
            .iter()
            .map(|cell| (cell.row, cell.col, cell.text.as_str()))
            .collect();
        assert_eq!(
            cells,
            vec![
                (1, 2, "11"),
                (1, 3, "22"),
                (1, 5, "44"),
                (2, 2, "55"),
                (2, 3, "66"),
                (2, 5, "88"),
            ]
        );
        assert_eq!(plan.skipped, 2);
    }

    #[test]
    fn an_anchor_on_a_read_only_column_moves_to_the_next_editable_one() {
        let plan = plan_paste("1\t2\n", (0, 0), &columns(), 5, all_writable);
        assert_eq!(plan.anchor, (0, 2), "从工号起：落到右边第一个可编辑的列");
        assert_eq!(plan.cells.len(), 2);
        assert_eq!(plan.skipped, 0);

        let plan = plan_paste("1\t2\n", (0, 4), &columns(), 5, all_writable);
        assert_eq!(
            plan.anchor,
            (0, 5),
            "从只读的公式列起：落到它右边的可编辑列"
        );

        // 右边已经没有可编辑的列：整块丢弃
        let plan = plan_paste("1\t2\n", (0, 99), &columns(), 5, all_writable);
        assert_eq!(plan.anchor, (0, 7));
        assert!(plan.cells.is_empty());
        assert_eq!(plan.skipped, 2);
    }

    #[test]
    fn what_overflows_the_right_or_bottom_edge_is_dropped_and_counted() {
        // 从最后一列起铺三列：后两格越出右边界
        let plan = plan_paste("5\t6\t7\n", (0, 6), &columns(), 5, all_writable);
        assert_eq!(plan.anchor, (0, 6));
        assert_eq!(plan.cells.len(), 1);
        assert_eq!(plan.skipped, 2);

        // 5 行的表，从第 4 行起铺三行：后两行越出底边，整行丢弃
        let plan = plan_paste("1\t2\n3\t4\n5\t6\n", (3, 2), &columns(), 5, all_writable);
        let rows: Vec<usize> = plan.cells.iter().map(|cell| cell.row).collect();
        assert_eq!(rows, vec![3, 3, 4, 4]);
        assert_eq!(plan.skipped, 2, "第 6 行的两格丢弃");
    }

    #[test]
    fn cells_the_page_forbids_are_skipped_without_shifting_the_rest() {
        // 第 2 行不能编辑（本月不计发）：这一行的格全部跳过，别的行照铺
        let writable = |row: usize, col: usize| row != 2 && all_writable(row, col);
        let plan = plan_paste("1\t2\t3\n4\t5\t6\n", (1, 2), &columns(), 5, writable);
        let cells: Vec<(usize, usize)> = plan.cells.iter().map(|c| (c.row, c.col)).collect();
        assert_eq!(cells, vec![(1, 2), (1, 3)]);
        // 第 1 行落在 sum 上的一格，加第 2 行的三格
        assert_eq!(plan.skipped, 4);
    }

    #[test]
    fn empty_text_plans_nothing() {
        let plan = plan_paste("", (0, 2), &columns(), 5, all_writable);
        assert!(plan.cells.is_empty());
        assert_eq!(plan.skipped, 0);
        assert_eq!(plan.width, 0);
    }

    #[test]
    fn tab_skips_read_only_columns_and_wraps_at_row_ends() {
        let next =
            |from: (usize, usize), forward: bool| next_editable(from, forward, 7, 5, all_writable);
        assert_eq!(next((0, 2), true), Some((0, 3)));
        assert_eq!(next((0, 3), true), Some((0, 5)), "跳过只读的 sum");
        assert_eq!(next((0, 6), true), Some((1, 2)), "行尾转到下一行");
        assert_eq!(next((4, 6), true), None, "最后一行最后一格之后到头了");
        assert_eq!(next((0, 3), false), Some((0, 2)));
        assert_eq!(next((0, 5), false), Some((0, 3)), "反向也跳过 sum");
        assert_eq!(
            next((1, 2), false),
            Some((0, 6)),
            "行首转到上一行最后一个可编辑格"
        );
        assert_eq!(next((0, 2), false), None, "第一行第一个可编辑格之前到头了");
    }

    #[test]
    fn tab_skips_rows_that_cannot_be_edited() {
        let writable = |row: usize, col: usize| row != 1 && all_writable(row, col);
        assert_eq!(
            next_editable((0, 6), true, 7, 5, writable),
            Some((2, 2)),
            "第 1 行不能编辑：转到第 2 行"
        );
        assert_eq!(
            next_editable((2, 2), false, 7, 5, writable),
            Some((0, 6)),
            "反向也跳过第 1 行"
        );
    }

    #[test]
    fn enter_moves_down_the_same_column_skipping_rows_that_cannot_be_edited() {
        assert_eq!(next_in_column((0, 2), true, 5, all_writable), Some((1, 2)));
        assert_eq!(
            next_in_column((4, 2), true, 5, all_writable),
            None,
            "最后一行到底了"
        );
        let writable = |row: usize, col: usize| row != 1 && all_writable(row, col);
        assert_eq!(next_in_column((0, 3), true, 5, writable), Some((2, 3)));
    }
}
