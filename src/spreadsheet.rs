use anyhow::{Context, Result};
use ironcalc::base::{
    Model,
    cell::CellValue,
    types::{Alignment, CellType, HorizontalAlignment, Style},
};
use ironcalc::export::save_to_xlsx;
use ironcalc::import::load_from_xlsx;
use std::collections::VecDeque;
use std::path::Path;

const MAX_UNDO_STACK: usize = 100;
pub const DEFAULT_CELL_WIDTH_PX: f32 = 112.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetFormat {
    Xlsx,
    Csv,
    Tsv,
}

impl SheetFormat {
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "csv" => Self::Csv,
            "tsv" => Self::Tsv,
            _ => Self::Xlsx,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Xlsx => "XLSX",
            Self::Csv => "CSV",
            Self::Tsv => "TSV",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Empty,
    Number,
    Text,
    Formula,
    Error,
    Bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellAlign {
    General,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellVisualStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub align: CellAlign,
    pub num_fmt: String,
}

impl Default for CellVisualStyle {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            align: CellAlign::General,
            num_fmt: "general".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRange {
    pub start_row: i32,
    pub start_col: i32,
    pub end_row: i32,
    pub end_col: i32,
}

impl CellRange {
    pub fn single(row: i32, col: i32) -> Self {
        let r = row.max(1);
        let c = col.max(1);
        Self {
            start_row: r,
            start_col: c,
            end_row: r,
            end_col: c,
        }
    }

    pub fn from_points(r1: i32, c1: i32, r2: i32, c2: i32) -> Self {
        Self {
            start_row: r1.max(1),
            start_col: c1.max(1),
            end_row: r2.max(1),
            end_col: c2.max(1),
        }
    }

    pub fn normalized(&self) -> (i32, i32, i32, i32) {
        let r1 = self.start_row.min(self.end_row).max(1);
        let r2 = self.start_row.max(self.end_row).max(1);
        let c1 = self.start_col.min(self.end_col).max(1);
        let c2 = self.start_col.max(self.end_col).max(1);
        (r1, c1, r2, c2)
    }

    pub fn contains(&self, row: i32, col: i32) -> bool {
        let (r1, c1, r2, c2) = self.normalized();
        row >= r1 && row <= r2 && col >= c1 && col <= c2
    }

    pub fn is_single(&self) -> bool {
        let (r1, c1, r2, c2) = self.normalized();
        r1 == r2 && c1 == c2
    }

    pub fn cell_count(&self) -> usize {
        let (r1, c1, r2, c2) = self.normalized();
        ((r2 - r1 + 1) as usize) * ((c2 - c1 + 1) as usize)
    }

    pub fn a1_notation(&self) -> String {
        let (r1, c1, r2, c2) = self.normalized();
        if r1 == r2 && c1 == c2 {
            cell_ref(r1, c1)
        } else {
            format!("{}:{}", cell_ref(r1, c1), cell_ref(r2, c2))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeStats {
    pub count: usize,
    pub numeric_count: usize,
    pub sum: f64,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
}

#[derive(Clone)]
struct UndoEntry {
    sheet: u32,
    cells: Vec<(i32, i32, String, Style)>,
}

pub struct SpreadsheetDoc {
    pub model: Model<'static>,
    pub format: SheetFormat,
    pub dirty: bool,
    undo_stack: VecDeque<UndoEntry>,
    redo_stack: VecDeque<UndoEntry>,
}

impl SpreadsheetDoc {
    pub fn open(path: &Path) -> Result<Self> {
        let format = SheetFormat::from_path(path);

        let mut model = match format {
            SheetFormat::Xlsx => {
                let path_str = path.to_string_lossy().to_string();
                load_from_xlsx(&path_str, "en", "UTC", "en")
                    .map_err(|e| anyhow::anyhow!("Failed to open XLSX {}: {e:?}", path.display()))?
            }
            SheetFormat::Csv | SheetFormat::Tsv => {
                let mut model = Model::new_empty("sheet", "en", "UTC", "en")
                    .map_err(|e| anyhow::anyhow!("IronCalc init error: {e}"))?;
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    model.workbook.name = name.to_string();
                }
                let delimiter = if format == SheetFormat::Tsv { b'\t' } else { b',' };
                let mut reader = csv::ReaderBuilder::new()
                    .has_headers(false)
                    .flexible(true)
                    .delimiter(delimiter)
                    .from_path(path)
                    .with_context(|| format!("read delimited file {}", path.display()))?;

                for (r_idx, record) in reader.records().enumerate() {
                    let record = record?;
                    let row = (r_idx + 1) as i32;
                    for (c_idx, field) in record.iter().enumerate() {
                        if !field.is_empty() {
                            let _ = model.set_user_input(0, row, (c_idx + 1) as i32, field.to_string());
                        }
                    }
                }
                model
            }
        };

        model.evaluate();
        Ok(Self {
            model,
            format,
            dirty: false,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
        })
    }

    pub fn new_empty(path: &Path) -> Result<Self> {
        let format = SheetFormat::from_path(path);
        let mut model = Model::new_empty("sheet", "en", "UTC", "en")
            .map_err(|e| anyhow::anyhow!("IronCalc init error: {e}"))?;
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            model.workbook.name = name.to_string();
        }
        model.evaluate();
        Ok(Self {
            model,
            format,
            dirty: false,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
        })
    }

    pub fn save(&mut self, path: &Path) -> Result<()> {
        match self.format {
            SheetFormat::Xlsx => self.export_xlsx(path)?,
            SheetFormat::Csv => self.export_delimited(0, path, b',')?,
            SheetFormat::Tsv => self.export_delimited(0, path, b'\t')?,
        }
        self.dirty = false;
        Ok(())
    }

    pub fn export_xlsx(&self, out: &Path) -> Result<()> {
        if let Some(parent) = out.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let path_str = out.to_string_lossy().to_string();
        save_to_xlsx(&self.model, &path_str)
            .map_err(|e| anyhow::anyhow!("Failed to save XLSX {}: {e:?}", out.display()))
    }

    pub fn export_csv(&self, sheet: u32, out: &Path) -> Result<()> {
        self.export_delimited(sheet, out, b',')
    }

    fn export_delimited(&self, sheet: u32, out: &Path, delimiter: u8) -> Result<()> {
        if let Some(parent) = out.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let (max_row, max_col) = self.sheet_bounds(sheet);
        let mut writer = csv::WriterBuilder::new()
            .delimiter(delimiter)
            .from_path(out)
            .with_context(|| format!("write delimited file {}", out.display()))?;

        if max_row > 0 && max_col > 0 {
            for r in 1..=max_row {
                let mut row_vals = Vec::with_capacity(max_col as usize);
                for c in 1..=max_col {
                    row_vals.push(self.display_value(sheet, r, c));
                }
                writer.write_record(&row_vals)?;
            }
        }
        writer.flush()?;
        Ok(())
    }

    pub fn sheet_names(&self) -> Vec<String> {
        self.model
            .get_worksheets_properties()
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    pub fn sheet_bounds(&self, sheet: u32) -> (i32, i32) {
        let mut max_row = 0;
        let mut max_col = 0;
        for cell in self.model.get_all_cells() {
            if cell.index == sheet {
                max_row = max_row.max(cell.row);
                max_col = max_col.max(cell.column);
            }
        }
        (max_row, max_col)
    }

    pub fn grid_dimensions(&self, sheet: u32) -> (i32, i32) {
        let (max_row, max_col) = self.sheet_bounds(sheet);
        ((max_row + 40).max(100), (max_col + 12).max(26))
    }

    pub fn display_value(&self, sheet: u32, row: i32, col: i32) -> String {
        if self.model.is_empty_cell(sheet, row, col).unwrap_or(true) {
            return String::new();
        }
        self.model
            .get_formatted_cell_value(sheet, row, col)
            .unwrap_or_default()
    }

    pub fn raw_input(&self, sheet: u32, row: i32, col: i32) -> String {
        if self.model.is_empty_cell(sheet, row, col).unwrap_or(true) {
            return String::new();
        }
        if let Ok(Some(formula)) = self.model.get_cell_formula(sheet, row, col) {
            return formula;
        }
        self.model
            .get_localized_cell_content(sheet, row, col)
            .unwrap_or_default()
    }

    pub fn cell_kind(&self, sheet: u32, row: i32, col: i32) -> CellKind {
        if self.model.is_empty_cell(sheet, row, col).unwrap_or(true) {
            return CellKind::Empty;
        }
        if let Ok(display) = self.model.get_formatted_cell_value(sheet, row, col)
            && display.starts_with('#')
        {
            return CellKind::Error;
        }
        if matches!(self.model.get_cell_formula(sheet, row, col), Ok(Some(_))) {
            return CellKind::Formula;
        }
        match self.model.get_cell_type(sheet, row, col) {
            Ok(CellType::Number) => CellKind::Number,
            Ok(CellType::LogicalValue) => CellKind::Bool,
            Ok(CellType::ErrorValue) => CellKind::Error,
            _ => CellKind::Text,
        }
    }

    pub fn cell_style(&self, sheet: u32, row: i32, col: i32) -> CellVisualStyle {
        let Ok(st) = self.model.get_style_for_cell(sheet, row, col) else {
            return CellVisualStyle::default();
        };
        let align = match st.alignment.as_ref().map(|a| &a.horizontal) {
            Some(HorizontalAlignment::Left) => CellAlign::Left,
            Some(HorizontalAlignment::Center) | Some(HorizontalAlignment::CenterContinuous) => {
                CellAlign::Center
            }
            Some(HorizontalAlignment::Right) => CellAlign::Right,
            _ => CellAlign::General,
        };
        CellVisualStyle {
            bold: st.font.b,
            italic: st.font.i,
            underline: st.font.u,
            strike: st.font.strike,
            align,
            num_fmt: st.num_fmt,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    fn capture_range(&self, sheet: u32, range: CellRange) -> UndoEntry {
        let (r1, c1, r2, c2) = range.normalized();
        let mut cells = Vec::with_capacity(((r2 - r1 + 1) * (c2 - c1 + 1)).min(4096) as usize);
        for r in r1..=r2 {
            for c in c1..=c2 {
                let raw = self.raw_input(sheet, r, c);
                let style = self.model.get_style_for_cell(sheet, r, c).unwrap_or_default();
                cells.push((r, c, raw, style));
            }
        }
        UndoEntry { sheet, cells }
    }

    fn push_undo(&mut self, entry: UndoEntry) {
        if self.undo_stack.len() >= MAX_UNDO_STACK {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(entry);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> Result<bool> {
        let Some(prev) = self.undo_stack.pop_back() else {
            return Ok(false);
        };
        let mut redo_cells = Vec::with_capacity(prev.cells.len());
        for &(r, c, _, _) in &prev.cells {
            let cur_raw = self.raw_input(prev.sheet, r, c);
            let cur_style = self
                .model
                .get_style_for_cell(prev.sheet, r, c)
                .unwrap_or_default();
            redo_cells.push((r, c, cur_raw, cur_style));
        }
        self.redo_stack.push_back(UndoEntry {
            sheet: prev.sheet,
            cells: redo_cells,
        });
        for (r, c, raw, style) in prev.cells {
            self.model
                .set_user_input(prev.sheet, r, c, raw)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let _ = self.model.set_cell_style(prev.sheet, r, c, &style);
        }
        self.model.evaluate();
        self.dirty = true;
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool> {
        let Some(next) = self.redo_stack.pop_back() else {
            return Ok(false);
        };
        let mut undo_cells = Vec::with_capacity(next.cells.len());
        for &(r, c, _, _) in &next.cells {
            let cur_raw = self.raw_input(next.sheet, r, c);
            let cur_style = self
                .model
                .get_style_for_cell(next.sheet, r, c)
                .unwrap_or_default();
            undo_cells.push((r, c, cur_raw, cur_style));
        }
        self.undo_stack.push_back(UndoEntry {
            sheet: next.sheet,
            cells: undo_cells,
        });
        for (r, c, raw, style) in next.cells {
            self.model
                .set_user_input(next.sheet, r, c, raw)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let _ = self.model.set_cell_style(next.sheet, r, c, &style);
        }
        self.model.evaluate();
        self.dirty = true;
        Ok(true)
    }

    pub fn range_stats(&self, sheet: u32, range: CellRange) -> RangeStats {
        let (r1, c1, r2, c2) = range.normalized();
        let mut count = 0usize;
        let mut numeric_count = 0usize;
        let mut sum = 0.0f64;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;

        for r in r1..=r2 {
            for c in c1..=c2 {
                if self.model.is_empty_cell(sheet, r, c).unwrap_or(true) {
                    continue;
                }
                count += 1;
                if let Ok(CellValue::Number(v)) = self.model.get_cell_value_by_index(sheet, r, c)
                    && v.is_finite()
                {
                    numeric_count += 1;
                    sum += v;
                    if v < min {
                        min = v;
                    }
                    if v > max {
                        max = v;
                    }
                }
            }
        }

        let avg = if numeric_count > 0 {
            sum / numeric_count as f64
        } else {
            0.0
        };
        if numeric_count == 0 {
            min = 0.0;
            max = 0.0;
        }
        RangeStats {
            count,
            numeric_count,
            sum,
            avg,
            min,
            max,
        }
    }

    pub fn set_cell(&mut self, sheet: u32, row: i32, col: i32, input: &str) -> Result<()> {
        if row < 1 || col < 1 {
            anyhow::bail!("Row and column indices must be >= 1");
        }
        let undo = self.capture_range(sheet, CellRange::single(row, col));
        self.model
            .set_user_input(sheet, row, col, input.to_string())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.push_undo(undo);
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn clear_range(&mut self, sheet: u32, range: CellRange) -> Result<()> {
        let (r1, c1, r2, c2) = range.normalized();
        let undo = self.capture_range(sheet, range);
        let mut changed = false;
        for r in r1..=r2 {
            for c in c1..=c2 {
                if !self.model.is_empty_cell(sheet, r, c).unwrap_or(true) {
                    self.model
                        .set_user_input(sheet, r, c, String::new())
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    changed = true;
                }
            }
        }
        if changed {
            self.push_undo(undo);
            self.model.evaluate();
            self.dirty = true;
        }
        Ok(())
    }

    pub fn copy_range_tsv(&self, sheet: u32, range: CellRange) -> String {
        let (r1, c1, r2, c2) = range.normalized();
        let mut rows_out = Vec::with_capacity((r2 - r1 + 1) as usize);
        for r in r1..=r2 {
            let mut cols_out = Vec::with_capacity((c2 - c1 + 1) as usize);
            for c in c1..=c2 {
                let raw = self.raw_input(sheet, r, c);
                if raw.starts_with('=') {
                    cols_out.push(raw);
                } else {
                    cols_out.push(self.display_value(sheet, r, c));
                }
            }
            rows_out.push(cols_out.join("\t"));
        }
        rows_out.join("\n")
    }

    pub fn paste_tsv(
        &mut self,
        sheet: u32,
        start_row: i32,
        start_col: i32,
        tsv: &str,
    ) -> Result<(usize, CellRange)> {
        let lines: Vec<&str> = tsv.lines().collect();
        let num_r = lines.len().max(1) as i32;
        let max_c = lines
            .iter()
            .map(|l| l.split('\t').count())
            .max()
            .unwrap_or(1)
            .max(1) as i32;
        let target_range = CellRange::from_points(
            start_row,
            start_col,
            start_row + num_r - 1,
            start_col + max_c - 1,
        );
        let undo = self.capture_range(sheet, target_range);
        let mut count = 0usize;
        for (r_off, line) in lines.iter().enumerate() {
            for (c_off, val) in line.split('\t').enumerate() {
                let row = start_row + r_off as i32;
                let col = start_col + c_off as i32;
                if row >= 1 && col >= 1 {
                    self.model
                        .set_user_input(sheet, row, col, val.to_string())
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    count += 1;
                }
            }
        }
        if count > 0 {
            self.push_undo(undo);
            self.model.evaluate();
            self.dirty = true;
        }
        Ok((count, target_range))
    }

    fn update_style_range<F>(&mut self, sheet: u32, range: CellRange, mut updater: F) -> Result<()>
    where
        F: FnMut(&mut Style),
    {
        let (r1, c1, r2, c2) = range.normalized();
        let undo = self.capture_range(sheet, range);
        for r in r1..=r2 {
            for c in c1..=c2 {
                let mut style = self.model.get_style_for_cell(sheet, r, c).unwrap_or_default();
                updater(&mut style);
                self.model
                    .set_cell_style(sheet, r, c, &style)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
        }
        self.push_undo(undo);
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn toggle_bold_range(&mut self, sheet: u32, range: CellRange) -> Result<()> {
        let (r1, c1, _, _) = range.normalized();
        let target = !self.cell_style(sheet, r1, c1).bold;
        self.update_style_range(sheet, range, |st| st.font.b = target)
    }

    pub fn toggle_italic_range(&mut self, sheet: u32, range: CellRange) -> Result<()> {
        let (r1, c1, _, _) = range.normalized();
        let target = !self.cell_style(sheet, r1, c1).italic;
        self.update_style_range(sheet, range, |st| st.font.i = target)
    }

    pub fn toggle_underline_range(&mut self, sheet: u32, range: CellRange) -> Result<()> {
        let (r1, c1, _, _) = range.normalized();
        let target = !self.cell_style(sheet, r1, c1).underline;
        self.update_style_range(sheet, range, |st| st.font.u = target)
    }

    pub fn set_alignment_range(
        &mut self,
        sheet: u32,
        range: CellRange,
        align: CellAlign,
    ) -> Result<()> {
        let horiz = match align {
            CellAlign::General => HorizontalAlignment::General,
            CellAlign::Left => HorizontalAlignment::Left,
            CellAlign::Center => HorizontalAlignment::Center,
            CellAlign::Right => HorizontalAlignment::Right,
        };
        self.update_style_range(sheet, range, |st| {
            let mut a = st.alignment.clone().unwrap_or(Alignment {
                horizontal: HorizontalAlignment::General,
                vertical: Default::default(),
                wrap_text: false,
            });
            a.horizontal = horiz.clone();
            st.alignment = Some(a);
        })
    }

    pub fn set_num_fmt_range(&mut self, sheet: u32, range: CellRange, num_fmt: &str) -> Result<()> {
        let fmt = num_fmt.to_string();
        self.update_style_range(sheet, range, |st| {
            st.num_fmt = fmt.clone();
        })
    }

    pub fn fill_down(&mut self, sheet: u32, range: CellRange) -> Result<()> {
        let (r1, c1, r2, c2) = range.normalized();
        let undo = self.capture_range(sheet, range);
        if r2 == r1 {
            if r1 <= 1 {
                return Ok(());
            }
            for c in c1..=c2 {
                let raw = self.raw_input(sheet, r1 - 1, c);
                let style = self
                    .model
                    .get_style_for_cell(sheet, r1 - 1, c)
                    .unwrap_or_default();
                let next_val = if raw.starts_with('=') {
                    shift_formula_refs(&raw, 1, 0)
                } else {
                    raw
                };
                self.model
                    .set_user_input(sheet, r1, c, next_val)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let _ = self.model.set_cell_style(sheet, r1, c, &style);
            }
        } else {
            for c in c1..=c2 {
                let src_raw = self.raw_input(sheet, r1, c);
                let src_style = self
                    .model
                    .get_style_for_cell(sheet, r1, c)
                    .unwrap_or_default();
                for r in (r1 + 1)..=r2 {
                    let dr = r - r1;
                    let val = if src_raw.starts_with('=') {
                        shift_formula_refs(&src_raw, dr, 0)
                    } else {
                        src_raw.clone()
                    };
                    self.model
                        .set_user_input(sheet, r, c, val)
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let _ = self.model.set_cell_style(sheet, r, c, &src_style);
                }
            }
        }
        self.push_undo(undo);
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn fill_right(&mut self, sheet: u32, range: CellRange) -> Result<()> {
        let (r1, c1, r2, c2) = range.normalized();
        let undo = self.capture_range(sheet, range);
        if c2 == c1 {
            if c1 <= 1 {
                return Ok(());
            }
            for r in r1..=r2 {
                let raw = self.raw_input(sheet, r, c1 - 1);
                let style = self
                    .model
                    .get_style_for_cell(sheet, r, c1 - 1)
                    .unwrap_or_default();
                let next_val = if raw.starts_with('=') {
                    shift_formula_refs(&raw, 0, 1)
                } else {
                    raw
                };
                self.model
                    .set_user_input(sheet, r, c1, next_val)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let _ = self.model.set_cell_style(sheet, r, c1, &style);
            }
        } else {
            for r in r1..=r2 {
                let src_raw = self.raw_input(sheet, r, c1);
                let src_style = self
                    .model
                    .get_style_for_cell(sheet, r, c1)
                    .unwrap_or_default();
                for c in (c1 + 1)..=c2 {
                    let dc = c - c1;
                    let val = if src_raw.starts_with('=') {
                        shift_formula_refs(&src_raw, 0, dc)
                    } else {
                        src_raw.clone()
                    };
                    self.model
                        .set_user_input(sheet, r, c, val)
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let _ = self.model.set_cell_style(sheet, r, c, &src_style);
                }
            }
        }
        self.push_undo(undo);
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn sort_range(
        &mut self,
        sheet: u32,
        range: CellRange,
        sort_col: i32,
        ascending: bool,
    ) -> Result<CellRange> {
        let (mut r1, mut c1, mut r2, mut c2) = range.normalized();
        let (max_r, max_c) = self.sheet_bounds(sheet);
        if r1 == r2 {
            if max_r <= 1 {
                return Ok(range);
            }
            // Smart header detection: if row 1 is all text/empty while row 2+ has numbers, keep row 1 fixed.
            let mut row1_has_num = false;
            let mut rest_has_num = false;
            for c in 1..=max_c {
                if matches!(self.cell_kind(sheet, 1, c), CellKind::Number) {
                    row1_has_num = true;
                }
                for r in 2..=max_r {
                    if matches!(self.cell_kind(sheet, r, c), CellKind::Number) {
                        rest_has_num = true;
                    }
                }
            }
            r1 = if !row1_has_num && rest_has_num { 2 } else { 1 };
            r2 = max_r;
            c1 = 1;
            c2 = max_c.max(sort_col);
        }
        if r2 <= r1 {
            return Ok(CellRange::from_points(r1, c1, r2, c2));
        }
        let sort_col = sort_col.clamp(c1, c2);
        let sort_rect = CellRange::from_points(r1, c1, r2, c2);
        let undo = self.capture_range(sheet, sort_rect);

        #[derive(Clone)]
        struct SortRow {
            key_empty: bool,
            key_num: Option<f64>,
            key_text: String,
            cells: Vec<(String, Style)>,
        }

        let mut rows = Vec::with_capacity((r2 - r1 + 1) as usize);
        for r in r1..=r2 {
            let key_empty = self.model.is_empty_cell(sheet, r, sort_col).unwrap_or(true);
            let key_num = match self.model.get_cell_value_by_index(sheet, r, sort_col) {
                Ok(CellValue::Number(v)) if v.is_finite() => Some(v),
                _ => None,
            };
            let key_text = self.display_value(sheet, r, sort_col).to_lowercase();
            let mut row_cells = Vec::with_capacity((c2 - c1 + 1) as usize);
            for c in c1..=c2 {
                let raw = self.raw_input(sheet, r, c);
                let style = self.model.get_style_for_cell(sheet, r, c).unwrap_or_default();
                row_cells.push((raw, style));
            }
            rows.push(SortRow {
                key_empty,
                key_num,
                key_text,
                cells: row_cells,
            });
        }

        rows.sort_by(|a, b| {
            // Always place empty cells at the bottom, like Excel/Sheets
            match (a.key_empty, b.key_empty) {
                (true, true) => return std::cmp::Ordering::Equal,
                (true, false) => return std::cmp::Ordering::Greater,
                (false, true) => return std::cmp::Ordering::Less,
                (false, false) => {}
            }
            let ord = match (a.key_num, b.key_num) {
                (Some(na), Some(nb)) => na.partial_cmp(&nb).unwrap_or(std::cmp::Ordering::Equal),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.key_text.cmp(&b.key_text),
            };
            if ascending { ord } else { ord.reverse() }
        });

        for (offset_r, srow) in rows.into_iter().enumerate() {
            let r = r1 + offset_r as i32;
            for (offset_c, (raw, style)) in srow.cells.into_iter().enumerate() {
                let c = c1 + offset_c as i32;
                self.model
                    .set_user_input(sheet, r, c, raw)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let _ = self.model.set_cell_style(sheet, r, c, &style);
            }
        }
        self.push_undo(undo);
        self.model.evaluate();
        self.dirty = true;
        Ok(sort_rect)
    }

    pub fn frozen_rows(&self, sheet: u32) -> i32 {
        self.model.get_frozen_rows_count(sheet).unwrap_or(0).max(0)
    }

    pub fn set_frozen_rows(&mut self, sheet: u32, frozen_rows: i32) -> Result<()> {
        self.model
            .set_frozen_rows(sheet, frozen_rows.max(0))
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.dirty = true;
        Ok(())
    }

    pub fn column_width_px(&self, sheet: u32, col: i32) -> f32 {
        self.model
            .get_column_width(sheet, col)
            .ok()
            .filter(|w| w.is_finite() && *w > 1.0)
            .map(|w| (w as f32).max(DEFAULT_CELL_WIDTH_PX).clamp(52.0, 420.0))
            .unwrap_or(DEFAULT_CELL_WIDTH_PX)
    }

    pub fn set_column_width_px(&mut self, sheet: u32, col: i32, width_px: f32) -> Result<()> {
        let clamped = (width_px as f64).clamp(52.0, 420.0);
        self.model
            .set_column_width(sheet, col, clamped)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.dirty = true;
        Ok(())
    }

    pub fn auto_fit_column(&mut self, sheet: u32, col: i32) -> Result<f32> {
        let (max_r, _) = self.sheet_bounds(sheet);
        let mut max_chars = 4usize;
        for r in 1..=max_r {
            let disp = self.display_value(sheet, r, col);
            let len = disp.chars().count();
            if len > max_chars {
                max_chars = len;
            }
        }
        let target_px = ((max_chars as f32) * 7.6 + 24.0).clamp(64.0, 380.0);
        self.set_column_width_px(sheet, col, target_px)?;
        Ok(target_px)
    }

    pub fn insert_quick_formula(
        &mut self,
        sheet: u32,
        range: CellRange,
        func: &str,
    ) -> Result<(i32, i32)> {
        let (r1, c1, r2, c2) = range.normalized();
        if !range.is_single() {
            let (dest_r, dest_c) = if r2 > r1 { (r2 + 1, c1) } else { (r1, c2 + 1) };
            let formula = format!("={func}({})", range.a1_notation());
            self.set_cell(sheet, dest_r, dest_c, &formula)?;
            return Ok((dest_r, dest_c));
        }

        // Single cell: scan upward for contiguous non-empty numeric cells (Excel AutoSum behavior)
        let mut top = r1 - 1;
        let mut found_num = false;
        while top >= 1 {
            if matches!(self.cell_kind(sheet, top, c1), CellKind::Number | CellKind::Formula) {
                found_num = true;
                top -= 1;
            } else if !found_num && self.model.is_empty_cell(sheet, top, c1).unwrap_or(true) {
                top -= 1;
            } else {
                break;
            }
        }
        let start_r = if found_num { (top + 1).max(1) } else { 1 };
        let end_r = (r1 - 1).max(start_r);
        let src = CellRange::from_points(start_r, c1, end_r, c1);
        let formula = format!("={func}({})", src.a1_notation());
        self.set_cell(sheet, r1, c1, &formula)?;
        Ok((r1, c1))
    }

    /// Excel-style Ctrl+Arrow jump to the edge of contiguous data (or next populated block).
    pub fn jump_edge_cell(&self, sheet: u32, row: i32, col: i32, dr: i32, dc: i32) -> (i32, i32) {
        let (max_r, max_c) = self.grid_dimensions(sheet);
        let (used_r, used_c) = self.sheet_bounds(sheet);
        let limit_r = used_r.max(row).max(1).min(max_r);
        let limit_c = used_c.max(col).max(1).min(max_c);
        let is_filled = |r: i32, c: i32| !self.model.is_empty_cell(sheet, r, c).unwrap_or(true);

        let mut r = row;
        let mut c = col;
        let next_r = r + dr;
        let next_c = c + dc;
        if next_r < 1 || next_r > max_r || next_c < 1 || next_c > max_c {
            return (r, c);
        }

        if is_filled(r, c) && is_filled(next_r, next_c) {
            while r + dr >= 1 && r + dr <= limit_r && c + dc >= 1 && c + dc <= limit_c {
                if is_filled(r + dr, c + dc) {
                    r += dr;
                    c += dc;
                } else {
                    break;
                }
            }
        } else {
            let mut nr = next_r;
            let mut nc = next_c;
            while nr >= 1 && nr <= limit_r && nc >= 1 && nc <= limit_c {
                if is_filled(nr, nc) {
                    return (nr, nc);
                }
                if (dr != 0 && nr == limit_r && dr > 0)
                    || (dr != 0 && nr == 1 && dr < 0)
                    || (dc != 0 && nc == limit_c && dc > 0)
                    || (dc != 0 && nc == 1 && dc < 0)
                {
                    break;
                }
                nr += dr;
                nc += dc;
            }
            if dr > 0 {
                r = limit_r;
            } else if dr < 0 {
                r = 1;
            }
            if dc > 0 {
                c = limit_c;
            } else if dc < 0 {
                c = 1;
            }
        }
        (r, c)
    }

    pub fn insert_row(&mut self, sheet: u32, row: i32) -> Result<()> {
        self.model
            .insert_rows(sheet, row.max(1), 1)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn delete_row(&mut self, sheet: u32, row: i32) -> Result<()> {
        self.model
            .delete_rows(sheet, row.max(1), 1)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn insert_col(&mut self, sheet: u32, col: i32) -> Result<()> {
        self.model
            .insert_columns(sheet, col.max(1), 1)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn delete_col(&mut self, sheet: u32, col: i32) -> Result<()> {
        self.model
            .delete_columns(sheet, col.max(1), 1)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }

    pub fn add_sheet(&mut self, name: Option<&str>) -> Result<String> {
        let created = match name {
            Some(n) if !n.trim().is_empty() => {
                let trimmed = n.trim().to_string();
                self.model
                    .add_sheet(&trimmed)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                trimmed
            }
            _ => self.model.new_sheet().0,
        };
        self.dirty = true;
        Ok(created)
    }

    pub fn rename_sheet(&mut self, old_name: &str, new_name: &str) -> Result<()> {
        self.model
            .rename_sheet(old_name, new_name.trim())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.dirty = true;
        Ok(())
    }

    pub fn delete_sheet(&mut self, sheet_index: u32) -> Result<()> {
        self.model
            .delete_sheet(sheet_index)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.model.evaluate();
        self.dirty = true;
        Ok(())
    }
}

pub fn col_label(mut col: i32) -> String {
    if col < 1 {
        return String::new();
    }
    let mut chars = Vec::new();
    while col > 0 {
        let rem = ((col - 1) % 26) as u8;
        chars.push((b'A' + rem) as char);
        col = (col - 1) / 26;
    }
    chars.into_iter().rev().collect()
}

pub fn parse_col_label(label: &str) -> Option<i32> {
    if label.is_empty() || !label.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let mut acc = 0i32;
    for b in label.bytes() {
        acc = acc.checked_mul(26)?.checked_add((b - b'A' + 1) as i32)?;
    }
    Some(acc)
}

pub fn cell_ref(row: i32, col: i32) -> String {
    format!("{}{}", col_label(col), row)
}

/// Shifts relative A1 cell references in a formula by `(dr, dc)` while respecting `$` anchors
/// and skipping string literals.
pub fn shift_formula_refs(formula: &str, dr: i32, dc: i32) -> String {
    let bytes = formula.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 8);
    let mut i = 0usize;
    let mut in_quotes = false;

    while i < len {
        let b = bytes[i];
        if b == b'"' {
            in_quotes = !in_quotes;
            out.push('"');
            i += 1;
            continue;
        }
        if in_quotes {
            let ch = formula[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        // Candidate cell ref starts at `$` or uppercase letter, preceded by non-identifier char
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';
        if prev_ok && (b == b'$' || b.is_ascii_uppercase()) {
            let mut j = i;
            let abs_col = bytes.get(j) == Some(&b'$');
            if abs_col {
                j += 1;
            }
            let col_start = j;
            while j < len && bytes[j].is_ascii_uppercase() && j - col_start < 3 {
                j += 1;
            }
            let col_end = j;
            if col_end > col_start {
                let abs_row = bytes.get(j) == Some(&b'$');
                if abs_row {
                    j += 1;
                }
                let row_start = j;
                while j < len && bytes[j].is_ascii_digit() && j - row_start < 7 {
                    j += 1;
                }
                let row_end = j;
                let next_ok = j >= len
                    || (!bytes[j].is_ascii_alphanumeric() && bytes[j] != b'(' && bytes[j] != b'_');
                if row_end > row_start && next_ok {
                    if let (Some(col_n), Ok(row_n)) = (
                        parse_col_label(&formula[col_start..col_end]),
                        formula[row_start..row_end].parse::<i32>(),
                    ) {
                        let new_col = if abs_col { col_n } else { (col_n + dc).max(1) };
                        let new_row = if abs_row { row_n } else { (row_n + dr).max(1) };
                        if abs_col {
                            out.push('$');
                        }
                        out.push_str(&col_label(new_col));
                        if abs_row {
                            out.push('$');
                        }
                        out.push_str(&new_row.to_string());
                        i = j;
                        continue;
                    }
                }
            }
        }

        let ch = formula[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

pub fn format_compact_stat(val: f64) -> String {
    if !val.is_finite() {
        return "0".to_string();
    }
    if (val - val.round()).abs() < 1e-9 && val.abs() < 1e12 {
        return format!("{}", val.round() as i64);
    }
    let s = format!("{val:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn col_labels_convert_correctly() {
        assert_eq!(col_label(1), "A");
        assert_eq!(col_label(26), "Z");
        assert_eq!(col_label(27), "AA");
        assert_eq!(cell_ref(12, 28), "AB12");
        assert_eq!(parse_col_label("AB"), Some(28));
    }

    #[test]
    fn xlsx_formula_evaluation_and_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("budget.xlsx");

        let mut doc = SpreadsheetDoc::new_empty(&path).unwrap();
        doc.set_cell(0, 1, 1, "10").unwrap();
        doc.set_cell(0, 2, 1, "20").unwrap();
        doc.set_cell(0, 3, 1, "30").unwrap();
        doc.set_cell(0, 4, 1, "=SUM(A1:A3)").unwrap();
        doc.set_cell(0, 5, 1, "=AVERAGE(A1:A3)").unwrap();

        assert_eq!(doc.display_value(0, 4, 1), "60");
        assert_eq!(doc.display_value(0, 5, 1), "20");
        assert_eq!(doc.cell_kind(0, 4, 1), CellKind::Formula);
        assert_eq!(doc.raw_input(0, 4, 1), "=SUM(A1:A3)");

        doc.save(&path).unwrap();
        assert!(!doc.dirty);

        let reopened = SpreadsheetDoc::open(&path).unwrap();
        assert_eq!(reopened.display_value(0, 4, 1), "60");
        assert_eq!(reopened.display_value(0, 5, 1), "20");
        assert_eq!(reopened.raw_input(0, 4, 1), "=SUM(A1:A3)");
    }

    #[test]
    fn csv_load_save_paste_and_clear() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("table.csv");
        std::fs::write(&path, "Item,Cost\nSword,50\nShield,30\n").unwrap();

        let mut doc = SpreadsheetDoc::open(&path).unwrap();
        assert_eq!(doc.display_value(0, 1, 1), "Item");
        assert_eq!(doc.display_value(0, 3, 2), "30");

        let (cnt, pasted_range) = doc.paste_tsv(0, 4, 1, "Potion\t15\nBow\t95").unwrap();
        assert_eq!(cnt, 4);
        assert_eq!(pasted_range.a1_notation(), "A4:B5");
        assert_eq!(doc.display_value(0, 5, 2), "95");

        doc.set_cell(0, 2, 2, "").unwrap();
        assert_eq!(doc.display_value(0, 2, 2), "");

        doc.save(&path).unwrap();
        let csv_out = std::fs::read_to_string(&path).unwrap();
        assert!(csv_out.contains("Bow,95"));
    }

    #[test]
    fn range_stats_copy_clear_undo_fill_sort_and_styles() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("pro.xlsx");
        let mut doc = SpreadsheetDoc::new_empty(&path).unwrap();

        doc.paste_tsv(0, 1, 1, "Name\tScore\nBob\t20\nAlice\t50\nCara\t10")
            .unwrap();
        let stats = doc.range_stats(0, CellRange::from_points(2, 2, 4, 2));
        assert_eq!(stats.count, 3);
        assert_eq!(stats.numeric_count, 3);
        assert!((stats.sum - 80.0).abs() < 1e-6);
        assert!((stats.min - 10.0).abs() < 1e-6);
        assert!((stats.max - 50.0).abs() < 1e-6);

        // Sort descending by Score (col B) on rows 2..=4
        doc.sort_range(0, CellRange::from_points(2, 1, 4, 2), 2, false)
            .unwrap();
        assert_eq!(doc.display_value(0, 2, 1), "Alice");
        assert_eq!(doc.display_value(0, 4, 1), "Cara");

        // Undo brings Bob back to row 2
        assert!(doc.undo().unwrap());
        assert_eq!(doc.display_value(0, 2, 1), "Bob");
        assert!(doc.redo().unwrap());
        assert_eq!(doc.display_value(0, 2, 1), "Alice");

        // Bold + Freeze + Formula fill down
        let hdr = CellRange::from_points(1, 1, 1, 2);
        doc.toggle_bold_range(0, hdr).unwrap();
        assert!(doc.cell_style(0, 1, 1).bold);
        doc.set_frozen_rows(0, 1).unwrap();
        assert_eq!(doc.frozen_rows(0), 1);

        doc.set_cell(0, 2, 3, "=B2*$B$2").unwrap();
        doc.fill_down(0, CellRange::from_points(2, 3, 4, 3))
            .unwrap();
        assert_eq!(doc.raw_input(0, 3, 3), "=B3*$B$2");
        assert_eq!(doc.raw_input(0, 4, 3), "=B4*$B$2");

        // Multi-cell copy TSV & clear range
        let tsv = doc.copy_range_tsv(0, CellRange::from_points(2, 1, 3, 2));
        assert_eq!(tsv, "Alice\t50\nBob\t20");
        doc.clear_range(0, CellRange::from_points(2, 1, 3, 2))
            .unwrap();
        assert_eq!(doc.display_value(0, 2, 1), "");
        assert_eq!(doc.display_value(0, 3, 2), "");
    }
}
