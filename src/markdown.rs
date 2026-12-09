//! Light Markdown, as AI answers use it, turned into Pango markup for a label.

use gtk::glib;

/// Light Markdown (headings, bullets, **bold**, `code`) as Pango markup.
pub fn to_pango(md: &str) -> String {
    let mut out = vec![];
    for line in md.lines() {
        let t = line.trim_start();
        let (prefix, rest, heading) = if let Some(h) = t.strip_prefix("### ").or(t.strip_prefix("## ")).or(t.strip_prefix("# ")) {
            ("", h, true)
        } else if let Some(b) = t.strip_prefix("- ").or(t.strip_prefix("* ")) {
            ("  •  ", b, false)
        } else {
            ("", line, false)
        };
        let mut s = String::new();
        let esc = glib::markup_escape_text(rest).to_string();
        let mut bold = false;
        let mut italic = false;
        let mut code = false;
        let mut chars = esc.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '*' && chars.peek() == Some(&'*') && !code {
                chars.next();
                s.push_str(if bold { "</b>" } else { "<b>" });
                bold = !bold;
            } else if ch == '*' && !code && (italic || chars.peek().is_some_and(|c| !c.is_whitespace())) {
                s.push_str(if italic { "</i>" } else { "<i>" });
                italic = !italic;
            } else if ch == '`' {
                s.push_str(if code { "</tt>" } else { "<tt>" });
                code = !code;
            } else {
                s.push(ch);
            }
        }
        // Close what's still open, innermost first.
        if code {
            s.push_str("</tt>");
        }
        if italic {
            s.push_str("</i>");
        }
        if bold {
            s.push_str("</b>");
        }
        out.push(if heading { format!("<b>{s}</b>") } else { format!("{prefix}{s}") });
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::pango;

    #[test]
    fn markdown_becomes_valid_markup() {
        let m = to_pango("# Title\n- **bold** and `code` <tag> & more\nplain **unclosed *it\n2 * 3 = *six*");
        assert!(pango::parse_markup(&m, '\0').is_ok(), "{m}");
        assert!(m.starts_with("<b>Title</b>\n  •  <b>bold</b>"));
        assert!(m.contains("&lt;tag&gt; &amp;"));
        assert!(m.ends_with("2 * 3 = <i>six</i>"), "{m}");
    }
}
