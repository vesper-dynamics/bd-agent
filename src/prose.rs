//! Remove leaked protocol delimiters only from display prose and dialogue.
//! Trace payloads and structured commands, arguments and patches stay literal.

const MARKERS: &[&str] = &[
    "<channel|>",
    "<|channel>",
    "<|channel|>",
    "<|end|>",
    "<|return|>",
    "<end_of_turn>",
    "<start_of_turn>",
    "<|im_end|>",
    "<|im_start|>",
];

/// A fragment filter holding at most one possible delimiter prefix.
#[derive(Default)]
pub struct Prose {
    pending: String,
}

impl Prose {
    /// Return all text that is no longer ambiguous, including literal angle brackets.
    pub fn feed(&mut self, fragment: &str) -> String {
        let mut output = String::with_capacity(fragment.len());
        for c in fragment.chars() {
            if self.pending.is_empty() && c != '<' {
                output.push(c);
                continue;
            }
            self.pending.push(c);
            if MARKERS.contains(&self.pending.as_str()) {
                self.pending.clear();
            } else if !MARKERS.iter().any(|m| m.starts_with(&self.pending)) {
                if c == '<' {
                    self.pending.pop();
                }
                output.push_str(&self.pending);
                self.pending.clear();
                if c == '<' {
                    self.pending.push(c);
                }
            }
        }
        output
    }

    /// Flush a literal prefix at the end of a complete answer.
    pub fn finish(&mut self) -> String {
        std::mem::take(&mut self.pending)
    }

    pub(crate) fn clean(text: &str) -> String {
        let mut filter = Self::default();
        filter.feed(text) + &filter.finish()
    }
}

#[test]
fn split_markers_are_removed_without_consuming_shell_syntax() {
    let mut filter = Prose::default();
    let text = "π<channel|> <input <<EOF <html> <|end|>ok<";
    let mut answer: String = text.chars().map(|c| filter.feed(&c.to_string())).collect();
    answer += &filter.finish();
    assert_eq!(answer, "π <input <<EOF <html> ok<");
}
