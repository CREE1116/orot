//! 한 글자만 조합할 수 있는 앱(카톡, PuTTY처럼 IMM32를 쓰는 앱)의 화면을 엔진에 맞추는 방법.
//!
//! 윈도우는 이런 앱에서 한글 조합을 한 글자만 허용한다. 그래서 마지막 글자만 조합으로 두고 앞은 바로 써넣은 뒤,
//! 단어 끝에서 바뀐 부분만 지우고 다시 쓴다.

#[derive(Default)]
pub struct Line {
    /// 아직 바뀔 수 있는 어절 중 앱에 이미 써넣은 부분
    pub written: String,
    /// 그 뒤에서 조합 중인 글자
    pub tail: String,
}

#[derive(Default)]
pub struct Edit {
    pub delete: usize,
    pub text: String,
}

impl Line {
    pub fn update(&mut self, commit: &str, preedit: &str) -> Edit {
        let tail = preedit.chars().next_back().filter(|c| matches!(c, 'ㄱ'..='ㅣ' | '가'..='힣'));
        let fixed = &preedit[..preedit.len() - tail.map_or(0, char::len_utf8)];
        let body = format!("{commit}{fixed}");
        let same: usize = self.written.chars().zip(body.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        let edit = Edit {
            delete: self.written[same..].chars().count(),
            text: body[same..].into(),
        };
        self.written = fixed.into();
        self.tail = tail.map(String::from).unwrap_or_default();
        edit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (확정, 조합)을 차례로 적용한 화면과 지운 글자 수
    fn screen(steps: &[(&str, &str)]) -> (String, usize) {
        let (mut line, mut doc, mut deleted) = (Line::default(), String::new(), 0);
        for (commit, preedit) in steps {
            let e = line.update(commit, preedit);
            doc.truncate(doc.char_indices().rev().nth(e.delete.wrapping_sub(1)).map_or(doc.len(), |(i, _)| i));
            doc += &e.text;
            deleted += e.delete;
        }
        (doc + &line.tail, deleted)
    }

    #[test]
    fn only_corrections_delete() {
        assert_eq!(screen(&[("", "ㅋ"), ("", "카"), ("", "캍"), ("", "카토"), ("", "카톡"), ("카톡 ", "")]), ("카톡 ".into(), 0));
        assert_eq!(screen(&[("", "d"), ("", "dk"), ("", "dks"), ("안 ", "")]), ("안 ".into(), 3));
        assert_eq!(screen(&[("", "카토"), ("", "카ㅌ"), ("", "카"), ("", "칵"), ("칵 ", "")]), ("칵 ".into(), 1));
        assert_eq!(screen(&[("", "새 "), ("", "새 ㄱ"), ("to ", "ㄱ"), ("rk ", "")]), ("to rk ".into(), 2));
    }
}
