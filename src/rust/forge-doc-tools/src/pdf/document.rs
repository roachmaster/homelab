use super::page::PdfPage;
use super::text::pdf_escape_string;
use super::types::{PdfLink, PdfMetadata};

/// Complete PDF 1.4 document builder.
#[derive(Clone, Debug, Default)]
pub struct PdfDocument {
    pub metadata: PdfMetadata,
    pub pages: Vec<PdfPage>,
}

impl PdfDocument {
    pub fn new(metadata: PdfMetadata) -> Self {
        Self {
            metadata,
            pages: Vec::new(),
        }
    }

    pub fn add_page(&mut self, page: PdfPage) {
        self.pages.push(page);
    }

    /// Serialize to deterministic PDF 1.4 bytes with valid xref table, outlines, and link annotations.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut objects: Vec<String> = Vec::new();
        let alloc = |objs: &mut Vec<String>, body: String| -> usize {
            objs.push(body);
            objs.len()
        };

        // Reserve fixed object numbers:
        // 1: Catalog, 2: Pages, 3: F1 Helvetica, 4: F2 Helvetica-Bold, 5: F3 Courier, 6: Info, 7: Outlines
        let catalog_id = alloc(&mut objects, String::new());
        let pages_id = alloc(&mut objects, String::new());
        let f1_id = alloc(
            &mut objects,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        );
        let f2_id = alloc(
            &mut objects,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".into(),
        );
        let f3_id = alloc(
            &mut objects,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".into(),
        );
        let info_id = alloc(
            &mut objects,
            format!(
                "<< /Title ({}) /Author ({}) /Subject ({}) /Keywords ({}) /Creator ({}) /CreationDate ({}) /ModDate ({}) >>",
                pdf_escape_string(&self.metadata.title),
                pdf_escape_string(&self.metadata.author),
                pdf_escape_string(&self.metadata.subject),
                pdf_escape_string(&self.metadata.keywords),
                pdf_escape_string(&self.metadata.creator),
                pdf_escape_string(&self.metadata.creation_date),
                pdf_escape_string(&self.metadata.mod_date),
            ),
        );
        let outlines_id = alloc(&mut objects, String::new());

        // Pre-allocate page IDs so internal GoTo links can reference any page forward/backward.
        let mut page_ids = Vec::with_capacity(self.pages.len());
        let mut key_to_page_id = std::collections::BTreeMap::new();
        for page in &self.pages {
            let pid = alloc(&mut objects, String::new());
            page_ids.push(pid);
            key_to_page_id.insert(page.key.clone(), pid);
        }

        // Build content streams, link annotations, and outline items.
        let mut outline_ids = Vec::with_capacity(self.pages.len());
        for (idx, page) in self.pages.iter().enumerate() {
            let pid = page_ids[idx];
            let stream_bytes = page.stream.as_bytes();
            let content_id = alloc(
                &mut objects,
                format!(
                    "<< /Length {} >>\nstream\n{}\nendstream",
                    stream_bytes.len(),
                    page.stream
                ),
            );

            let mut annot_ids = Vec::new();
            for link in &page.links {
                let body = match link {
                    PdfLink::Uri { rect, url } => format!(
                        "<< /Type /Annot /Subtype /Link /Rect [{:.2} {:.2} {:.2} {:.2}] /Border [0 0 0] /A << /S /URI /URI ({}) >> >>",
                        rect[0], rect[1], rect[2], rect[3], pdf_escape_string(url)
                    ),
                    PdfLink::Internal { rect, target_key } => {
                        let target_pid = key_to_page_id.get(target_key).copied().unwrap_or(pid);
                        format!(
                            "<< /Type /Annot /Subtype /Link /Rect [{:.2} {:.2} {:.2} {:.2}] /Border [0 0 0] /Dest [{target_pid} 0 R /Fit] >>",
                            rect[0], rect[1], rect[2], rect[3]
                        )
                    }
                };
                annot_ids.push(alloc(&mut objects, body));
            }

            let annots_part = if annot_ids.is_empty() {
                String::new()
            } else {
                let refs: Vec<String> = annot_ids.iter().map(|id| format!("{id} 0 R")).collect();
                format!(" /Annots [{}]", refs.join(" "))
            };
            objects[pid - 1] = format!(
                "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /Font << /F1 {f1_id} 0 R /F2 {f2_id} 0 R /F3 {f3_id} 0 R >> >> /Contents {content_id} 0 R{annots_part} >>",
                page.width, page.height
            );

            let oid = alloc(&mut objects, String::new());
            outline_ids.push(oid);
        }

        for (idx, &oid) in outline_ids.iter().enumerate() {
            let pid = page_ids[idx];
            let title = pdf_escape_string(&self.pages[idx].outline_title);
            let prev = if idx > 0 {
                format!(" /Prev {} 0 R", outline_ids[idx - 1])
            } else {
                String::new()
            };
            let next = if idx + 1 < outline_ids.len() {
                format!(" /Next {} 0 R", outline_ids[idx + 1])
            } else {
                String::new()
            };
            objects[oid - 1] = format!(
                "<< /Title ({title}) /Parent {outlines_id} 0 R /Dest [{pid} 0 R /Fit]{prev}{next} >>"
            );
        }

        if let (Some(&first), Some(&last)) = (outline_ids.first(), outline_ids.last()) {
            objects[outlines_id - 1] = format!(
                "<< /Type /Outlines /First {first} 0 R /Last {last} 0 R /Count {} >>",
                outline_ids.len()
            );
        } else {
            objects[outlines_id - 1] = "<< /Type /Outlines /Count 0 >>".into();
        }

        let kids: Vec<String> = page_ids.iter().map(|id| format!("{id} 0 R")).collect();
        objects[pages_id - 1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            page_ids.len()
        );
        objects[catalog_id - 1] = format!(
            "<< /Type /Catalog /Pages {pages_id} 0 R /Outlines {outlines_id} 0 R /PageMode /UseOutlines >>"
        );

        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
        let mut offsets = vec![0usize];
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            let obj_str = format!("{} 0 obj\n{body}\nendobj\n", i + 1);
            out.extend_from_slice(obj_str.as_bytes());
        }
        let xref_offset = out.len();
        let xref_header = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        out.extend_from_slice(xref_header.as_bytes());
        for off in &offsets[1..] {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        let trailer = format!(
            "trailer\n<< /Size {} /Root {catalog_id} 0 R /Info {info_id} 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        );
        out.extend_from_slice(trailer.as_bytes());
        out
    }
}
