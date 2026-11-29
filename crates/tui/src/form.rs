//! Tiny form widget model for the login and registration screens.

use icq_client::protocol::Status;

#[derive(Clone, Debug)]
pub enum FieldKind {
    Text,
    Password,
    Check(bool),
    Status(Status),
}

#[derive(Clone, Debug)]
pub struct Field {
    pub label: &'static str,
    pub value: String,
    pub kind: FieldKind,
}

impl Field {
    pub fn text(label: &'static str, value: impl Into<String>) -> Field {
        Field {
            label,
            value: value.into(),
            kind: FieldKind::Text,
        }
    }

    pub fn password(label: &'static str, value: impl Into<String>) -> Field {
        Field {
            label,
            value: value.into(),
            kind: FieldKind::Password,
        }
    }

    pub fn check(label: &'static str, on: bool) -> Field {
        Field {
            label,
            value: String::new(),
            kind: FieldKind::Check(on),
        }
    }

    pub fn status(label: &'static str, s: Status) -> Field {
        Field {
            label,
            value: String::new(),
            kind: FieldKind::Status(s),
        }
    }

    pub fn display(&self) -> String {
        match &self.kind {
            FieldKind::Text => self.value.clone(),
            FieldKind::Password => "*".repeat(self.value.chars().count()),
            FieldKind::Check(on) => if *on { "[x]" } else { "[ ]" }.to_string(),
            FieldKind::Status(s) => format!("< {} >", s.label()),
        }
    }

    pub fn is_editable_text(&self) -> bool {
        matches!(self.kind, FieldKind::Text | FieldKind::Password)
    }
}

#[derive(Clone, Debug)]
pub struct Form {
    pub fields: Vec<Field>,
    pub focus: usize,
}

impl Form {
    pub fn new(fields: Vec<Field>) -> Form {
        Form { fields, focus: 0 }
    }

    pub fn next(&mut self) {
        self.focus = (self.focus + 1) % self.fields.len();
    }

    pub fn prev(&mut self) {
        self.focus = (self.focus + self.fields.len() - 1) % self.fields.len();
    }

    pub fn focused(&mut self) -> &mut Field {
        &mut self.fields[self.focus]
    }

    fn index(&self, label: &str) -> usize {
        self.fields
            .iter()
            .position(|f| f.label == label)
            .unwrap_or_else(|| panic!("no field {label}"))
    }

    pub fn get(&self, label: &str) -> &str {
        &self.fields[self.index(label)].value
    }

    pub fn set(&mut self, label: &str, value: impl Into<String>) {
        let i = self.index(label);
        self.fields[i].value = value.into();
    }

    pub fn checked(&self, label: &str) -> bool {
        matches!(self.fields[self.index(label)].kind, FieldKind::Check(true))
    }

    pub fn set_checked(&mut self, label: &str, on: bool) {
        let i = self.index(label);
        self.fields[i].kind = FieldKind::Check(on);
    }

    pub fn status_of(&self, label: &str) -> Status {
        match self.fields[self.index(label)].kind {
            FieldKind::Status(s) => s,
            _ => Status::Online,
        }
    }

    pub fn focus_label(&mut self, label: &str) {
        self.focus = self.index(label);
    }

    pub fn type_char(&mut self, c: char) {
        let f = self.focused();
        if f.is_editable_text() {
            f.value.push(c);
        } else {
            self.toggle(1);
        }
    }

    pub fn backspace(&mut self) {
        let f = self.focused();
        if f.is_editable_text() {
            f.value.pop();
        }
    }

    /// Toggles a checkbox or cycles a status selector.
    pub fn toggle(&mut self, dir: i32) {
        let f = self.focused();
        match &mut f.kind {
            FieldKind::Check(on) => *on = !*on,
            FieldKind::Status(s) => {
                let all = Status::SELECTABLE;
                let i = all.iter().position(|x| x == s).unwrap_or(0) as i32;
                let n = all.len() as i32;
                *s = all[((i + dir).rem_euclid(n)) as usize];
            }
            _ => {}
        }
    }
}
