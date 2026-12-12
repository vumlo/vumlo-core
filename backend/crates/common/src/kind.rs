use crate::text_enum;

/// What kind of person an account is (ADR-0101). The kind caps what the person may hold: a
/// student never holds a staff ability, whatever role they are given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Student,
    Staff,
}
text_enum!(Kind { Student => "student", Staff => "staff" });

#[cfg(test)]
mod tests;
