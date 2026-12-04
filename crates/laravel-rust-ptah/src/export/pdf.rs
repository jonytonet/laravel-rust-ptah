//! O PDF da exportacao, desenhado a mao como o `PtahFpdf` do ptah PHP (1.66.0): titulo,
//! linha de dados (data, total, o aviso do limite), a tabela com o cabecalho repetido em
//! toda pagina, linhas zebradas, "Pagina X de Y" no rodape e a caixa dos totalizadores.
//!
//! As linhas chegam uma a uma (o chamador le o banco em blocos) e cada pagina pronta e
//! comprimida e escrita na hora: so a pagina atual fica aberta. O rodape de cada pagina vai
//! num fluxo proprio, escrito no fim, quando o total de paginas e conhecido.
//!
//! Fontes base do PDF (Helvetica, sem embutir nada) em WinAnsi: os acentos do portugues
//! saem; um caractere fora do cp1252 (cirilico, CJK, emoji) vira `?` — a mesma limitacao
//! do FPDF.

use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};

use super::fonts::{HELVETICA, HELVETICA_BOLD};

/// Uma celula com mais linhas que isto e cortada com "...".
const MAX_LINES: usize = 4;
const MARGIN: f32 = 10.0;
const PAD_X: f32 = 1.2;
const PAD_Y: f32 = 1.0;
/// Pontos por milimetro (o `k` do FPDF).
const K: f32 = 72.0 / 25.4;
/// O recuo do texto de um `Cell` do FPDF (cMargin).
const CELL_MARGIN: f32 = 1.0;

#[derive(Clone, Copy)]
enum Face {
    Regular,
    Bold,
}

impl Face {
    fn name(self) -> Name<'static> {
        match self {
            Self::Regular => Name(b"F1"),
            Self::Bold => Name(b"F2"),
        }
    }

    fn widths(self) -> &'static [u16; 256] {
        match self {
            Self::Regular => &HELVETICA,
            Self::Bold => &HELVETICA_BOLD,
        }
    }
}

pub struct PtahPdf {
    pdf: Pdf,
    next: i32,
    /// Largura e altura da pagina (mm).
    w: f32,
    h: f32,
    font_pt: f32,
    line_height: f32,
    /// `{p}` e `{nb}` trocados no rodape.
    page_template: String,
    /// O fluxo de cada pagina ja escrita.
    pages: Vec<Ref>,
    current: Option<Content>,
    y: f32,
    widths: Vec<f32>,
    headers: Vec<Vec<u8>>,
    row_index: usize,
}

/// UTF-8 → Windows-1252 (as fontes base do PDF); fora dele, `?`.
pub fn encode(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c as u32 {
            0..=0x7F | 0xA0..=0xFF => c as u32 as u8,
            _ => match c {
                '€' => 0x80,
                '‚' => 0x82,
                'ƒ' => 0x83,
                '„' => 0x84,
                '…' => 0x85,
                '†' => 0x86,
                '‡' => 0x87,
                'ˆ' => 0x88,
                '‰' => 0x89,
                'Š' => 0x8A,
                '‹' => 0x8B,
                'Œ' => 0x8C,
                'Ž' => 0x8E,
                '‘' => 0x91,
                '’' => 0x92,
                '“' => 0x93,
                '”' => 0x94,
                '•' => 0x95,
                '–' => 0x96,
                '—' => 0x97,
                '˜' => 0x98,
                '™' => 0x99,
                'š' => 0x9A,
                '›' => 0x9B,
                'œ' => 0x9C,
                'ž' => 0x9E,
                'Ÿ' => 0x9F,
                _ => b'?',
            },
        })
        .collect()
}

impl PtahPdf {
    /// `orientation`: `landscape` ou `portrait` (A4). `page_template`: "Pagina {p} de {nb}".
    pub fn new(orientation: &str, font_pt: f32, page_template: &str) -> Self {
        let (w, h) = if orientation == "landscape" { (297.0, 210.0) } else { (210.0, 297.0) };
        Self {
            pdf: Pdf::new(),
            // 1 catalogo, 2 arvore de paginas, 3 e 4 as fontes, 5 as informacoes.
            next: 6,
            w,
            h,
            font_pt,
            line_height: font_pt * 0.3528 * 1.4,
            page_template: page_template.to_owned(),
            pages: Vec::new(),
            current: None,
            y: MARGIN,
            widths: Vec::new(),
            headers: Vec::new(),
            row_index: 0,
        }
    }

    fn alloc(&mut self) -> Ref {
        let id = Ref::new(self.next);
        self.next += 1;
        id
    }

    /// A largura para a tabela (mm).
    pub fn usable_width(&self) -> f32 {
        self.w - 2.0 * MARGIN
    }

    /// A largura de um texto ja em cp1252 (mm).
    fn string_width(face: Face, size_pt: f32, text: &[u8]) -> f32 {
        let units: u32 = text.iter().map(|b| u32::from(face.widths()[*b as usize])).sum();
        units as f32 * size_pt / 1000.0 / K
    }

    fn content(&mut self) -> &mut Content {
        self.current.get_or_insert_with(Content::new)
    }

    fn flush_page(&mut self) {
        if let Some(content) = self.current.take() {
            let id = self.alloc();
            let data = miniz_oxide::deflate::compress_to_vec_zlib(&content.finish(), 6);
            self.pdf.stream(id, &data).filter(Filter::FlateDecode);
            self.pages.push(id);
        }
    }

    fn add_page(&mut self) {
        self.flush_page();
        self.current = Some(Content::new());
        self.y = MARGIN;
    }

    fn fill(&mut self, rgb: (u8, u8, u8)) {
        self.content().set_fill_rgb(f32::from(rgb.0) / 255.0, f32::from(rgb.1) / 255.0, f32::from(rgb.2) / 255.0);
    }

    fn stroke(&mut self, rgb: (u8, u8, u8), width_mm: f32) {
        let c = self.content();
        c.set_stroke_rgb(f32::from(rgb.0) / 255.0, f32::from(rgb.1) / 255.0, f32::from(rgb.2) / 255.0);
        c.set_line_width(width_mm * K);
    }

    /// Um retangulo cheio (x, y do topo, em mm).
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: (u8, u8, u8)) {
        self.fill(rgb);
        let page_h = self.h;
        let c = self.content();
        c.rect(x * K, (page_h - y - h) * K, w * K, h * K);
        c.fill_nonzero();
    }

    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32) {
        let page_h = self.h;
        let c = self.content();
        c.move_to(x1 * K, (page_h - y1) * K);
        c.line_to(x2 * K, (page_h - y2) * K);
        c.stroke();
    }

    /// O `Text` do FPDF: `y` e a linha de base, do topo.
    fn text(&mut self, x: f32, y: f32, face: Face, size_pt: f32, rgb: (u8, u8, u8), bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.fill(rgb);
        let page_h = self.h;
        let c = self.content();
        c.begin_text();
        c.set_font(face.name(), size_pt);
        c.next_line(x * K, (page_h - y) * K);
        c.show(Str(bytes));
        c.end_text();
    }

    /// O `Cell(w, h, texto)` do FPDF numa linha: alinhado a esquerda, ao centro ou a direita.
    fn cell(&mut self, x: f32, y: f32, w: f32, h: f32, face: Face, size_pt: f32, rgb: (u8, u8, u8), bytes: &[u8], align: char) {
        let sw = Self::string_width(face, size_pt, bytes);
        let tx = match align {
            'C' => x + (w - sw) / 2.0,
            'R' => x + w - CELL_MARGIN - sw,
            _ => x + CELL_MARGIN,
        };
        let baseline = y + 0.5 * h + 0.3 * size_pt / K;
        self.text(tx, baseline, face, size_pt, rgb, bytes);
    }

    /// O titulo, a linha de dados e (truncado) o aviso do limite, na primeira pagina.
    pub fn title(&mut self, title: &str, meta: &str, notice: Option<&str>) {
        self.add_page();
        let width = self.w - 2.0 * MARGIN;
        let y = self.y;
        self.cell(MARGIN, y, width, 7.0, Face::Bold, 14.0, (15, 23, 42), &encode(title), 'L');
        self.y += 7.0;
        let y = self.y;
        self.cell(MARGIN, y, width, 5.0, Face::Regular, 7.0, (100, 116, 139), &encode(meta), 'L');
        self.y += 5.0;
        if let Some(notice) = notice {
            let y = self.y;
            self.rect(MARGIN, y + 0.5, width, 5.0, (255, 251, 235));
            self.cell(MARGIN, y + 0.5, width, 5.0, Face::Regular, 7.0, (146, 64, 14), &encode(notice), 'L');
            self.y += 6.0;
        }
        self.stroke((100, 116, 139), 0.5);
        let y = self.y + 1.0;
        self.line(MARGIN, y, self.w - MARGIN, y);
        self.stroke((100, 116, 139), 0.2);
        self.y += 4.0;
    }

    /// `headers` ja em maiusculas; `widths` em mm, somando `usable_width()`.
    pub fn start_table(&mut self, headers: &[String], widths: Vec<f32>) {
        self.headers = headers.iter().map(|h| encode(h)).collect();
        self.widths = widths;
        self.table_header();
    }

    fn bottom(&self) -> f32 {
        self.h - 15.0
    }

    fn table_header(&mut self) {
        let y = self.y;
        let headers = self.headers.clone();
        let lines: Vec<Vec<Vec<u8>>> = headers.iter().zip(self.widths.clone()).map(|(h, w)| self.wrap(Face::Bold, h, w)).collect();
        let max = lines.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let height = max as f32 * self.line_height + 2.0 * PAD_Y + 1.0;
        let total: f32 = self.widths.iter().sum();
        self.rect(MARGIN, y, total, height, (241, 245, 249));
        self.draw_cells(&lines, y, Face::Bold, (15, 23, 42));
        self.stroke((203, 213, 225), 0.4);
        self.line(MARGIN, y + height, MARGIN + total, y + height);
        self.stroke((226, 232, 240), 0.2);
        self.y = y + height;
        self.row_index = 0;
    }

    /// Uma linha da tabela (UTF-8); abre outra pagina, com o cabecalho, quando nao cabe.
    pub fn table_row(&mut self, cells: &[String]) {
        let lines: Vec<Vec<Vec<u8>>> = self.widths.clone().into_iter().enumerate().map(|(i, w)| self.wrap(Face::Regular, &encode(cells.get(i).map_or("", String::as_str)), w)).collect();
        let max = lines.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let height = max as f32 * self.line_height + 2.0 * PAD_Y;
        if self.y + height > self.bottom() {
            self.add_page();
            self.table_header();
        }
        let y = self.y;
        let total: f32 = self.widths.iter().sum();
        if self.row_index % 2 == 1 {
            self.rect(MARGIN, y, total, height, (248, 250, 252));
        }
        self.row_index += 1;
        self.draw_cells(&lines, y, Face::Regular, (30, 41, 59));
        self.stroke((226, 232, 240), 0.2);
        self.line(MARGIN, y + height, MARGIN + total, y + height);
        self.y = y + height;
    }

    /// A caixa dos totalizadores: (rotulo, valor) em UTF-8.
    pub fn totalizers(&mut self, heading: &str, items: &[(String, String)]) {
        let row_h = 6.0;
        let box_h = 10.0 + items.len() as f32 * row_h;
        self.y += 8.0;
        if self.y + box_h > self.bottom() {
            self.add_page();
        }
        let top = self.y;
        let width = self.usable_width();
        let inner = width - 6.0;
        self.rect(MARGIN, top, width, box_h, (248, 250, 252));
        self.stroke((203, 213, 225), 0.2);
        let page_h = self.h;
        let c = self.content();
        c.rect(MARGIN * K, (page_h - top - box_h) * K, width * K, box_h * K);
        c.stroke();
        self.cell(MARGIN + 3.0 - CELL_MARGIN + CELL_MARGIN, top + 2.0, inner, 6.0, Face::Bold, 10.0, (15, 23, 42), &encode(heading), 'L');
        let mut y = top + 8.0;
        for (label, value) in items {
            self.cell(MARGIN + 3.0, y, inner * 0.7, row_h, Face::Regular, 8.0, (71, 85, 105), &encode(label), 'L');
            self.cell(MARGIN + 3.0 + inner * 0.7, y, inner * 0.3, row_h, Face::Bold, 9.0, (15, 23, 42), &encode(value), 'R');
            y += row_h;
        }
        self.y = y;
    }

    fn draw_cells(&mut self, lines: &[Vec<Vec<u8>>], y: f32, face: Face, rgb: (u8, u8, u8)) {
        let mut x = MARGIN;
        let (lh, size) = (self.line_height, self.font_pt);
        for (i, cell) in lines.iter().enumerate() {
            for (n, line) in cell.iter().enumerate() {
                self.text(x + PAD_X, y + PAD_Y + n as f32 * lh + lh * 0.72, face, size, rgb, line);
            }
            x += self.widths[i];
        }
    }

    /// Quebra `text` (cp1252, um byte por caractere) em linhas que cabem em `width`;
    /// passando de MAX_LINES, a ultima termina em "...".
    fn wrap(&self, face: Face, text: &[u8], width: f32) -> Vec<Vec<u8>> {
        let max = width - 2.0 * PAD_X;
        let size = self.font_pt;
        let measure = |t: &[u8]| Self::string_width(face, size, t);
        if text.is_empty() || (!text.contains(&b'\n') && !text.contains(&b'\r') && measure(text) <= max) {
            return vec![text.to_vec()];
        }
        let mut lines: Vec<Vec<u8>> = Vec::new();
        for paragraph in split_lines(text) {
            let mut line: Vec<u8> = Vec::new();
            for word in paragraph.split(|b| *b == b' ') {
                let mut candidate = line.clone();
                if !candidate.is_empty() {
                    candidate.push(b' ');
                }
                candidate.extend_from_slice(word);
                if measure(&candidate) <= max {
                    line = candidate;
                    continue;
                }
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                let mut word = word.to_vec();
                while word.len() > 1 && measure(&word) > max {
                    let mut fit = 1;
                    while fit < word.len() && measure(&word[..fit + 1]) <= max {
                        fit += 1;
                    }
                    lines.push(word[..fit].to_vec());
                    word = word[fit..].to_vec();
                }
                line = word;
            }
            lines.push(line);
            if lines.len() > MAX_LINES {
                break;
            }
        }
        if lines.len() <= MAX_LINES {
            return lines;
        }
        lines.truncate(MAX_LINES);
        let mut last = lines[MAX_LINES - 1].clone();
        while last.last() == Some(&b' ') {
            last.pop();
        }
        while !last.is_empty() && measure(&[last.as_slice(), b"..."].concat()) > max {
            last.pop();
        }
        last.extend_from_slice(b"...");
        lines[MAX_LINES - 1] = last;
        lines
    }

    /// Fecha o documento: o rodape de cada pagina, a arvore, as fontes e o catalogo.
    pub fn finish(mut self, title: &str) -> Vec<u8> {
        if self.current.is_none() && self.pages.is_empty() {
            self.add_page();
        }
        self.flush_page();
        let (catalog, tree, regular, bold, info) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
        let total = self.pages.len();
        let mut kids = Vec::with_capacity(total);
        for (index, body) in self.pages.clone().into_iter().enumerate() {
            let text = self.page_template.replace("{p}", &(index + 1).to_string()).replace("{nb}", &total.to_string());
            let mut footer = Content::new();
            let bytes = encode(&text);
            let sw = Self::string_width(Face::Regular, 8.0, &bytes);
            let width = self.w - 2.0 * MARGIN;
            let x = MARGIN + (width - sw) / 2.0;
            let baseline = (self.h - 10.0) + 2.5 + 0.3 * 8.0 / K;
            footer.set_fill_rgb(148.0 / 255.0, 163.0 / 255.0, 184.0 / 255.0);
            footer.begin_text();
            footer.set_font(Face::Regular.name(), 8.0);
            footer.next_line(x * K, (self.h - baseline) * K);
            footer.show(Str(&bytes));
            footer.end_text();
            let footer_id = self.alloc();
            self.pdf.stream(footer_id, &footer.finish());
            let page_id = self.alloc();
            let mut page = self.pdf.page(page_id);
            page.media_box(Rect::new(0.0, 0.0, self.w * K, self.h * K));
            page.parent(tree);
            page.contents_array([body, footer_id]);
            let mut resources = page.resources();
            let mut fonts = resources.fonts();
            fonts.pair(Face::Regular.name(), regular);
            fonts.pair(Face::Bold.name(), bold);
            fonts.finish();
            resources.finish();
            page.finish();
            kids.push(page_id);
        }
        self.pdf.pages(tree).kids(kids).count(total as i32);
        self.pdf.catalog(catalog).pages(tree);
        self.pdf.type1_font(regular).base_font(Name(b"Helvetica")).encoding_predefined(Name(b"WinAnsiEncoding"));
        self.pdf.type1_font(bold).base_font(Name(b"Helvetica-Bold")).encoding_predefined(Name(b"WinAnsiEncoding"));
        self.pdf.document_info(info).creator(TextStr("Ptah")).title(TextStr(title));
        self.pdf.finish()
    }
}

/// As linhas de um texto cp1252 (`\r\n`, `\r` e `\n`).
fn split_lines(text: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![Vec::new()];
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            b'\r' => {
                out.push(Vec::new());
                if text.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            b'\n' => out.push(Vec::new()),
            b => out.last_mut().expect("uma linha").push(b),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cp1252() {
        assert_eq!(encode("Ração €"), vec![b'R', b'a', 0xE7, 0xE3, b'o', b' ', 0x80]);
        assert_eq!(encode("Пр"), b"??".to_vec());
    }

    #[test]
    fn quebra_e_corta() {
        let pdf = PtahPdf::new("portrait", 7.0, "{p}/{nb}");
        let long = encode(&"palavra ".repeat(80));
        let lines = pdf.wrap(Face::Regular, &long, 30.0);
        assert_eq!(lines.len(), MAX_LINES);
        assert!(lines[MAX_LINES - 1].ends_with(b"..."));
        assert_eq!(pdf.wrap(Face::Regular, b"curto", 30.0), vec![b"curto".to_vec()]);
        let word = pdf.wrap(Face::Regular, &encode(&"x".repeat(60)), 20.0);
        assert!(word.len() > 1, "uma palavra maior que a coluna e partida");
        assert_eq!(pdf.wrap(Face::Regular, b"a\nb", 30.0), vec![b"a".to_vec(), b"b".to_vec()]);
    }

    #[test]
    fn documento_com_cabecalho_em_toda_pagina() {
        let mut pdf = PtahPdf::new("landscape", 6.75, "Página {p} de {nb}");
        pdf.title("Pedidos", "Data de exportação: 02/12/2026", Some("Limite"));
        let width = pdf.usable_width();
        pdf.start_table(&["CÓDIGO".into(), "DESCRIÇÃO".into()], vec![width / 3.0, width * 2.0 / 3.0]);
        for i in 0..400 {
            pdf.table_row(&[format!("PED-{i}"), "Ração Premium".into()]);
        }
        pdf.totalizers("Totalizadores", &[("Total (Soma)".into(), "1.234,56".into())]);
        let pages = pdf.pages.len() + 1;
        let bytes = pdf.finish("Pedidos");
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(pages > 3, "400 linhas em mais de 3 paginas");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(&format!("/Count {pages}")), "a arvore tem as {pages} paginas");
        assert!(text.contains("WinAnsiEncoding"));
    }
}
