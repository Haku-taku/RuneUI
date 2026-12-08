//! Names hashed once at the boundary.

use core::fmt;

/// A class name, element id or custom-property name reduced to one integer.
///
/// The hash is content-stable FNV-1a, so a literal and a name assembled at
/// runtime produce the same symbol without a shared registry. Matching only ever
/// compares symbols; release builds accept the 1-in-2^64 collision.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Symbol(u64);

impl Symbol {
    /// The symbol of a literal name, usable in a `const`.
    pub const fn str(name: &'static str) -> Self {
        Self(hash(name))
    }

    /// The symbol of a name assembled at runtime; keep the result, do not rebuild it
    /// every frame.
    pub const fn of(name: &str) -> Self {
        Self(hash(name))
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Restore a symbol from a hash made by the same FNV-1a function.
    pub const fn from_u64(value: u64) -> Self {
        Self(value)
    }
}

impl From<&str> for Symbol {
    fn from(name: &str) -> Self {
        Self::of(name)
    }
}

impl fmt::Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Symbol({:#018x})", self.0)
    }
}

/// A CSS custom-property name, hashed at the boundary like every other name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CustomProperty(Symbol);

impl CustomProperty {
    pub const fn str(name: &'static str) -> Self {
        Self(Symbol::str(name))
    }

    pub const fn of(name: &str) -> Self {
        Self(Symbol::of(name))
    }

    pub const fn from_u64(value: u64) -> Self {
        Self(Symbol::from_u64(value))
    }

    pub const fn as_u64(self) -> u64 {
        self.0.as_u64()
    }
}

impl From<&str> for CustomProperty {
    fn from(name: &str) -> Self {
        Self::of(name)
    }
}

impl fmt::Debug for CustomProperty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CustomProperty({:#018x})", self.0.as_u64())
    }
}

const fn hash(name: &str) -> u64 {
    let bytes = name.as_bytes();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut index = 0;
    while index < bytes.len() {
        hash ^= bytes[index] as u64;
        hash = hash.wrapping_mul(0x1000_0000_01b3);
        index += 1;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::Symbol;

    #[test]
    fn a_literal_and_a_runtime_name_hash_alike() {
        // A compiled sheet and a parsed one must agree without a shared registry.
        assert_eq!(Symbol::str("--accent"), Symbol::of("--accent"));
        assert_ne!(Symbol::str("--accent"), Symbol::str("--accent-hover"));
    }

    #[test]
    fn a_symbol_restored_from_a_ui_core_hash_matches_its_name() {
        // ui-core's `Class` stores `Id::str(name).as_u64()`; CSS must read that same hash.
        let raw = ui_core::Id::str("primary").as_u64();
        assert_eq!(Symbol::from_u64(raw), Symbol::of("primary"));
    }
}
