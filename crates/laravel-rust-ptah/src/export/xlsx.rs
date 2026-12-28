//! A planilha da exportacao (CrudExport do ptah PHP): a primeira linha com os rotulos em
//! negrito, corpo 12, fundo `E2E8F0`; uma linha por registro. Em memoria constante (cada
//! linha escrita vai para um arquivo temporario do `rust_xlsxwriter`), entao exportar o
//! teto inteiro nao segura as linhas na memoria. A largura das colunas sai do cabecalho e
//! da primeira leva de linhas (no modo de memoria constante elas vem antes dos dados).
//!
//! O texto vai sempre como texto (`write_string`): nunca vira formula, entao o `'` que o
//! PHP poe na frente de um `=` nao e preciso.

use rust_xlsxwriter::{Color, Format, Workbook};

use super::Cell;

pub struct Sheet {
    workbook: Workbook,
    headers: Vec<String>,
    row: u32,
}

fn failed(error: rust_xlsxwriter::XlsxError) -> laravel::Error {
    laravel::Error::msg(format!("ptah: the spreadsheet failed: {error}"))
}

impl Sheet {
    pub fn new(headers: Vec<String>) -> Self {
        Self { workbook: Workbook::new(), headers, row: 0 }
    }

    /// A folha, o cabecalho e as larguras (pela amostra).
    pub fn start(&mut self, sample: &[Vec<Cell>]) -> laravel::Result<()> {
        let headers = self.headers.clone();
        let sheet = self.workbook.add_worksheet_with_constant_memory().map_err(failed)?;
        // O nome da aba do PhpSpreadsheet (o export do PHP): `Worksheet`, nao o `Sheet1` do Excel.
        sheet.set_name("Worksheet").map_err(failed)?;
        for (i, header) in headers.iter().enumerate() {
            let longest = sample
                .iter()
                .filter_map(|cells| cells.get(i))
                .map(|cell| match cell {
                    Cell::Text(s) => s.chars().count(),
                    Cell::Number(n) => n.to_string().len(),
                    Cell::Empty => 0,
                })
                .chain([header.chars().count() + 2])
                .max()
                .unwrap_or(8);
            sheet.set_column_width(i as u16, (longest.clamp(6, 60) as f64) + 1.0).map_err(failed)?;
        }
        let bold = Format::new().set_bold().set_font_size(12).set_background_color(Color::RGB(0x00E2_E8F0));
        for (i, header) in headers.iter().enumerate() {
            sheet.write_string_with_format(0, i as u16, header, &bold).map_err(failed)?;
        }
        self.row = 1;
        Ok(())
    }

    pub fn row(&mut self, cells: &[Cell]) -> laravel::Result<()> {
        let row = self.row;
        let sheet = self.workbook.worksheet_from_index(0).map_err(failed)?;
        for (i, cell) in cells.iter().enumerate() {
            match cell {
                Cell::Number(n) => {
                    sheet.write_number(row, i as u16, *n).map_err(failed)?;
                }
                Cell::Text(s) => {
                    sheet.write_string(row, i as u16, s).map_err(failed)?;
                }
                Cell::Empty => {}
            }
        }
        self.row += 1;
        Ok(())
    }

    pub fn finish(mut self) -> laravel::Result<Vec<u8>> {
        self.workbook.save_to_buffer().map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planilha_com_cabecalho_e_numeros() {
        let mut sheet = Sheet::new(vec!["Código".into(), "Total".into()]);
        sheet.start(&[vec![Cell::Text("PED-001".into()), Cell::Number(1234.56)]]).unwrap();
        sheet.row(&[Cell::Text("PED-001".into()), Cell::Number(1234.56)]).unwrap();
        sheet.row(&[Cell::Text("=1+1".into()), Cell::Empty]).unwrap();
        let bytes = sheet.finish().unwrap();
        assert!(bytes.starts_with(b"PK"), "um xlsx e um zip");
        let book: calamine::Xlsx<_> = calamine::open_workbook_from_rs(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(calamine::Reader::sheet_names(&book), ["Worksheet"], "a aba e a do PhpSpreadsheet");
    }
}
