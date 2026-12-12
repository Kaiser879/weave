use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Clip at grapheme boundaries and pad to an exact number of terminal cells.
pub fn fit(value: &str, width: usize) -> String {
    let clean: String = value.chars().filter(|c| !c.is_control()).collect();
    let clipped = clean.width() > width;
    let budget = width.saturating_sub(usize::from(clipped));
    let mut result = String::new();
    let mut used = 0;
    for grapheme in clean.graphemes(true) {
        let cells = grapheme.width();
        if used + cells > budget {
            break;
        }
        result.push_str(grapheme);
        used += cells;
    }
    if clipped && width > 0 {
        result.push('…');
        used += 1;
    }
    result.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
    result
}

pub fn ascii(value: &str) -> String {
    value
        .graphemes(true)
        .map(|g| {
            if g.is_ascii() {
                g.to_owned()
            } else {
                let width = g.width();
                if width == 0 {
                    String::new()
                } else {
                    format!("{:<width$}", "?")
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clips_and_pads_without_splitting_graphemes() {
        for value in [
            "Hello",
            "مرحبا",
            "Hello مرحبا",
            "中文",
            "e\u{301}",
            "👨‍💻 dev",
            "🇮🇶 flag",
        ] {
            for width in 0..20 {
                assert_eq!(fit(value, width).width(), width, "{value:?} at {width}");
                assert_eq!(ascii(&fit(value, width)).width(), width);
                assert!(ascii(&fit(value, width)).is_ascii());
            }
        }
        assert_eq!(fit("e\u{301}x", 1), "…");
        assert_eq!(fit("👨‍💻 dev", 4), "👨‍💻 …");
        assert_eq!(fit("中文", 5), "中文 ");
        assert_eq!(fit("مرحبا", 5), "مرحبا");
    }
}
