//! CSS `font-variant-*` longhands as OpenType feature switches.
//!
//! Each longhand keeps the keywords it states, not a materialised feature list. The
//! list is built when the value reaches a run, so `normal` can replace an inherited
//! value without writing zeros and an explicit `font-feature-settings` tag always
//! wins.

use super::{Features, FontFeature};

/// One stack buffer for the switches a longhand states.
///
/// The largest longhand states five tags: common ligatures contribute `liga` and
/// `clig`, and numeric states at most five groups.
struct Switches {
    items: [FontFeature; 8],
    len: usize,
}

impl Switches {
    const fn new() -> Self {
        Self {
            items: [FontFeature::new(*b"\0\0\0\0", 0); 8],
            len: 0,
        }
    }

    fn push(&mut self, tag: [u8; 4], value: u32) {
        debug_assert!(
            self.len < self.items.len(),
            "a font-variant value states more switches than the buffer holds"
        );
        self.items[self.len] = FontFeature::new(tag, value);
        self.len += 1;
    }

    fn as_slice(&self) -> &[FontFeature] {
        &self.items[..self.len]
    }
}

/// CSS `font-variant-ligatures`.
///
/// A value is a set of keyword bits. The parser rejects a value that states both
/// sides of one group; [`Self::NORMAL`] is empty and leaves the face's defaults alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontVariantLigatures(u16);

impl FontVariantLigatures {
    /// The initial value: no switch, so common ligatures and contextual forms follow
    /// the face's own defaults.
    pub const NORMAL: Self = Self(0);
    /// Every group is off.
    pub const NONE: Self = Self(
        Self::NO_COMMON_LIGATURES.0
            | Self::NO_DISCRETIONARY_LIGATURES.0
            | Self::NO_HISTORICAL_LIGATURES.0
            | Self::NO_CONTEXTUAL.0,
    );

    pub const COMMON_LIGATURES: Self = Self(1 << 0);
    pub const NO_COMMON_LIGATURES: Self = Self(1 << 1);
    pub const DISCRETIONARY_LIGATURES: Self = Self(1 << 2);
    pub const NO_DISCRETIONARY_LIGATURES: Self = Self(1 << 3);
    pub const HISTORICAL_LIGATURES: Self = Self(1 << 4);
    pub const NO_HISTORICAL_LIGATURES: Self = Self(1 << 5);
    pub const CONTEXTUAL: Self = Self(1 << 6);
    pub const NO_CONTEXTUAL: Self = Self(1 << 7);

    const COMMON_GROUP: u16 = Self::COMMON_LIGATURES.0 | Self::NO_COMMON_LIGATURES.0;
    const DISCRETIONARY_GROUP: u16 =
        Self::DISCRETIONARY_LIGATURES.0 | Self::NO_DISCRETIONARY_LIGATURES.0;
    const HISTORICAL_GROUP: u16 = Self::HISTORICAL_LIGATURES.0 | Self::NO_HISTORICAL_LIGATURES.0;
    const CONTEXTUAL_GROUP: u16 = Self::CONTEXTUAL.0 | Self::NO_CONTEXTUAL.0;
    const GROUPS: [u16; 4] = [
        Self::COMMON_GROUP,
        Self::DISCRETIONARY_GROUP,
        Self::HISTORICAL_GROUP,
        Self::CONTEXTUAL_GROUP,
    ];

    /// Builder: `other` replaces each group it states.
    ///
    /// Parser code rejects a contradiction with [`Self::conflicts`] first; this is the
    /// builder-side "last statement wins" form.
    pub const fn with(self, other: Self) -> Self {
        Self((self.0 & !other.group_mask()) | other.0)
    }

    /// Whether `other` states a group this value already states.
    pub const fn conflicts(self, other: Self) -> bool {
        self.0 & other.group_mask() != 0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The bits a `css!` macro embeds; the layout is not a public contract.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// The inverse of [`Self::bits`], for the `css!` macro.
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// Apply the stated switches, leaving a tag the run already states alone.
    pub fn features(self, features: Features) -> Features {
        let mut switches = Switches::new();
        if self.contains(Self::COMMON_LIGATURES) {
            switches.push(*b"liga", 1);
            switches.push(*b"clig", 1);
        }
        if self.contains(Self::NO_COMMON_LIGATURES) {
            switches.push(*b"liga", 0);
            switches.push(*b"clig", 0);
        }
        if self.contains(Self::DISCRETIONARY_LIGATURES) {
            switches.push(*b"dlig", 1);
        }
        if self.contains(Self::NO_DISCRETIONARY_LIGATURES) {
            switches.push(*b"dlig", 0);
        }
        if self.contains(Self::HISTORICAL_LIGATURES) {
            switches.push(*b"hlig", 1);
        }
        if self.contains(Self::NO_HISTORICAL_LIGATURES) {
            switches.push(*b"hlig", 0);
        }
        if self.contains(Self::CONTEXTUAL) {
            switches.push(*b"calt", 1);
        }
        if self.contains(Self::NO_CONTEXTUAL) {
            switches.push(*b"calt", 0);
        }
        features.with_defaults(switches.as_slice())
    }

    const fn group_mask(self) -> u16 {
        let mut mask = 0;
        let mut index = 0;
        while index < Self::GROUPS.len() {
            if self.0 & Self::GROUPS[index] != 0 {
                mask |= Self::GROUPS[index];
            }
            index += 1;
        }
        mask
    }
}

/// CSS `font-variant-numeric`.
///
/// Figure, spacing and fraction forms each choose one keyword; `ordinal` and
/// `slashed-zero` are independent switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontVariantNumeric(u8);

impl FontVariantNumeric {
    /// The initial value: no switch.
    pub const NORMAL: Self = Self(0);

    pub const LINING_NUMS: Self = Self(1 << 0);
    pub const OLDSTYLE_NUMS: Self = Self(1 << 1);
    pub const PROPORTIONAL_NUMS: Self = Self(1 << 2);
    pub const TABULAR_NUMS: Self = Self(1 << 3);
    pub const DIAGONAL_FRACTIONS: Self = Self(1 << 4);
    pub const STACKED_FRACTIONS: Self = Self(1 << 5);
    pub const ORDINAL: Self = Self(1 << 6);
    pub const SLASHED_ZERO: Self = Self(1 << 7);

    const FIGURE_GROUP: u8 = Self::LINING_NUMS.0 | Self::OLDSTYLE_NUMS.0;
    const SPACING_GROUP: u8 = Self::PROPORTIONAL_NUMS.0 | Self::TABULAR_NUMS.0;
    const FRACTION_GROUP: u8 = Self::DIAGONAL_FRACTIONS.0 | Self::STACKED_FRACTIONS.0;
    const ORDINAL_GROUP: u8 = Self::ORDINAL.0;
    const ZERO_GROUP: u8 = Self::SLASHED_ZERO.0;
    const GROUPS: [u8; 5] = [
        Self::FIGURE_GROUP,
        Self::SPACING_GROUP,
        Self::FRACTION_GROUP,
        Self::ORDINAL_GROUP,
        Self::ZERO_GROUP,
    ];

    /// Builder: `other` replaces each group it states.
    pub const fn with(self, other: Self) -> Self {
        Self((self.0 & !other.group_mask()) | other.0)
    }

    /// Whether `other` states a group this value already states.
    pub const fn conflicts(self, other: Self) -> bool {
        self.0 & other.group_mask() != 0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The bits a `css!` macro embeds; the layout is not a public contract.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// The inverse of [`Self::bits`], for the `css!` macro.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Apply the stated switches, leaving a tag the run already states alone.
    pub fn features(self, features: Features) -> Features {
        let mut switches = Switches::new();
        if self.contains(Self::LINING_NUMS) {
            switches.push(*b"lnum", 1);
        }
        if self.contains(Self::OLDSTYLE_NUMS) {
            switches.push(*b"onum", 1);
        }
        if self.contains(Self::PROPORTIONAL_NUMS) {
            switches.push(*b"pnum", 1);
        }
        if self.contains(Self::TABULAR_NUMS) {
            switches.push(*b"tnum", 1);
        }
        if self.contains(Self::DIAGONAL_FRACTIONS) {
            switches.push(*b"frac", 1);
        }
        if self.contains(Self::STACKED_FRACTIONS) {
            switches.push(*b"afrc", 1);
        }
        if self.contains(Self::ORDINAL) {
            switches.push(*b"ordn", 1);
        }
        if self.contains(Self::SLASHED_ZERO) {
            switches.push(*b"zero", 1);
        }
        features.with_defaults(switches.as_slice())
    }

    const fn group_mask(self) -> u8 {
        let mut mask = 0;
        let mut index = 0;
        while index < Self::GROUPS.len() {
            if self.0 & Self::GROUPS[index] != 0 {
                mask |= Self::GROUPS[index];
            }
            index += 1;
        }
        mask
    }
}

/// CSS `font-variant-east-asian`.
///
/// Japanese forms, simplified/traditional forms, width and ruby are separate groups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontVariantEastAsian(u16);

impl FontVariantEastAsian {
    /// The initial value: no switch.
    pub const NORMAL: Self = Self(0);

    pub const JIS78: Self = Self(1 << 0);
    pub const JIS83: Self = Self(1 << 1);
    pub const JIS90: Self = Self(1 << 2);
    pub const JIS04: Self = Self(1 << 3);
    pub const SIMPLIFIED: Self = Self(1 << 4);
    pub const TRADITIONAL: Self = Self(1 << 5);
    pub const FULL_WIDTH: Self = Self(1 << 6);
    pub const PROPORTIONAL_WIDTH: Self = Self(1 << 7);
    pub const RUBY: Self = Self(1 << 8);

    const VARIANT_GROUP: u16 = Self::JIS78.0
        | Self::JIS83.0
        | Self::JIS90.0
        | Self::JIS04.0
        | Self::SIMPLIFIED.0
        | Self::TRADITIONAL.0;
    const WIDTH_GROUP: u16 = Self::FULL_WIDTH.0 | Self::PROPORTIONAL_WIDTH.0;
    const RUBY_GROUP: u16 = Self::RUBY.0;
    const GROUPS: [u16; 3] = [Self::VARIANT_GROUP, Self::WIDTH_GROUP, Self::RUBY_GROUP];

    /// Builder: `other` replaces each group it states.
    pub const fn with(self, other: Self) -> Self {
        Self((self.0 & !other.group_mask()) | other.0)
    }

    /// Whether `other` states a group this value already states.
    pub const fn conflicts(self, other: Self) -> bool {
        self.0 & other.group_mask() != 0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The bits a `css!` macro embeds; the layout is not a public contract.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// The inverse of [`Self::bits`], for the `css!` macro.
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// Apply the stated switches, leaving a tag the run already states alone.
    pub fn features(self, features: Features) -> Features {
        let mut switches = Switches::new();
        if self.contains(Self::JIS78) {
            switches.push(*b"jp78", 1);
        }
        if self.contains(Self::JIS83) {
            switches.push(*b"jp83", 1);
        }
        if self.contains(Self::JIS90) {
            switches.push(*b"jp90", 1);
        }
        if self.contains(Self::JIS04) {
            switches.push(*b"jp04", 1);
        }
        if self.contains(Self::SIMPLIFIED) {
            switches.push(*b"smpl", 1);
        }
        if self.contains(Self::TRADITIONAL) {
            switches.push(*b"trad", 1);
        }
        if self.contains(Self::FULL_WIDTH) {
            switches.push(*b"fwid", 1);
        }
        if self.contains(Self::PROPORTIONAL_WIDTH) {
            switches.push(*b"pwid", 1);
        }
        if self.contains(Self::RUBY) {
            switches.push(*b"ruby", 1);
        }
        features.with_defaults(switches.as_slice())
    }

    const fn group_mask(self) -> u16 {
        let mut mask = 0;
        let mut index = 0;
        while index < Self::GROUPS.len() {
            if self.0 & Self::GROUPS[index] != 0 {
                mask |= Self::GROUPS[index];
            }
            index += 1;
        }
        mask
    }
}

/// CSS `font-variant-caps`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontVariantCaps {
    #[default]
    Normal,
    SmallCaps,
    AllSmallCaps,
    PetiteCaps,
    AllPetiteCaps,
    Unicase,
    TitlingCaps,
}

impl FontVariantCaps {
    /// Apply the stated switches, leaving a tag the run already states alone.
    pub fn features(self, features: Features) -> Features {
        let mut switches = Switches::new();
        match self {
            Self::Normal => {}
            Self::SmallCaps => switches.push(*b"smcp", 1),
            Self::AllSmallCaps => {
                switches.push(*b"smcp", 1);
                switches.push(*b"c2sc", 1);
            }
            Self::PetiteCaps => switches.push(*b"pcap", 1),
            Self::AllPetiteCaps => {
                switches.push(*b"pcap", 1);
                switches.push(*b"c2pc", 1);
            }
            Self::Unicase => switches.push(*b"unic", 1),
            Self::TitlingCaps => switches.push(*b"titl", 1),
        }
        features.with_defaults(switches.as_slice())
    }
}

/// CSS `font-variant-position`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontVariantPosition {
    #[default]
    Normal,
    Sub,
    Super,
}

impl FontVariantPosition {
    /// Apply the stated switches, leaving a tag the run already states alone.
    pub fn features(self, features: Features) -> Features {
        let mut switches = Switches::new();
        match self {
            Self::Normal => {}
            Self::Sub => switches.push(*b"subs", 1),
            Self::Super => switches.push(*b"sups", 1),
        }
        features.with_defaults(switches.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(features: Features) -> Vec<([u8; 4], u32)> {
        features
            .as_slice()
            .iter()
            .map(|feature| (feature.tag, feature.value))
            .collect()
    }

    #[test]
    fn every_variant_keyword_maps_to_its_opentype_switch() {
        let ligatures = |value: FontVariantLigatures| pairs(value.features(Features::NONE));
        assert_eq!(
            ligatures(FontVariantLigatures::NORMAL),
            Vec::<([u8; 4], u32)>::new()
        );
        assert_eq!(
            ligatures(FontVariantLigatures::NONE),
            [
                (*b"liga", 0),
                (*b"clig", 0),
                (*b"dlig", 0),
                (*b"hlig", 0),
                (*b"calt", 0),
            ]
        );
        assert_eq!(
            ligatures(FontVariantLigatures::COMMON_LIGATURES),
            [(*b"liga", 1), (*b"clig", 1)]
        );
        assert_eq!(
            ligatures(FontVariantLigatures::DISCRETIONARY_LIGATURES),
            [(*b"dlig", 1)]
        );
        assert_eq!(
            ligatures(FontVariantLigatures::HISTORICAL_LIGATURES),
            [(*b"hlig", 1)]
        );
        assert_eq!(ligatures(FontVariantLigatures::CONTEXTUAL), [(*b"calt", 1)]);

        let caps = |value: FontVariantCaps| pairs(value.features(Features::NONE));
        assert_eq!(caps(FontVariantCaps::Normal), Vec::<([u8; 4], u32)>::new());
        assert_eq!(caps(FontVariantCaps::SmallCaps), [(*b"smcp", 1)]);
        assert_eq!(
            caps(FontVariantCaps::AllSmallCaps),
            [(*b"smcp", 1), (*b"c2sc", 1)]
        );
        assert_eq!(caps(FontVariantCaps::PetiteCaps), [(*b"pcap", 1)]);
        assert_eq!(
            caps(FontVariantCaps::AllPetiteCaps),
            [(*b"pcap", 1), (*b"c2pc", 1)]
        );
        assert_eq!(caps(FontVariantCaps::Unicase), [(*b"unic", 1)]);
        assert_eq!(caps(FontVariantCaps::TitlingCaps), [(*b"titl", 1)]);

        let numeric = |value: FontVariantNumeric| pairs(value.features(Features::NONE));
        assert_eq!(
            numeric(FontVariantNumeric::NORMAL),
            Vec::<([u8; 4], u32)>::new()
        );
        assert_eq!(numeric(FontVariantNumeric::LINING_NUMS), [(*b"lnum", 1)]);
        assert_eq!(numeric(FontVariantNumeric::OLDSTYLE_NUMS), [(*b"onum", 1)]);
        assert_eq!(
            numeric(FontVariantNumeric::PROPORTIONAL_NUMS),
            [(*b"pnum", 1)]
        );
        assert_eq!(numeric(FontVariantNumeric::TABULAR_NUMS), [(*b"tnum", 1)]);
        assert_eq!(
            numeric(FontVariantNumeric::DIAGONAL_FRACTIONS),
            [(*b"frac", 1)]
        );
        assert_eq!(
            numeric(FontVariantNumeric::STACKED_FRACTIONS),
            [(*b"afrc", 1)]
        );
        assert_eq!(numeric(FontVariantNumeric::ORDINAL), [(*b"ordn", 1)]);
        assert_eq!(numeric(FontVariantNumeric::SLASHED_ZERO), [(*b"zero", 1)]);

        let east_asian = |value: FontVariantEastAsian| pairs(value.features(Features::NONE));
        assert_eq!(
            east_asian(FontVariantEastAsian::NORMAL),
            Vec::<([u8; 4], u32)>::new()
        );
        assert_eq!(east_asian(FontVariantEastAsian::JIS78), [(*b"jp78", 1)]);
        assert_eq!(east_asian(FontVariantEastAsian::JIS83), [(*b"jp83", 1)]);
        assert_eq!(east_asian(FontVariantEastAsian::JIS90), [(*b"jp90", 1)]);
        assert_eq!(east_asian(FontVariantEastAsian::JIS04), [(*b"jp04", 1)]);
        assert_eq!(
            east_asian(FontVariantEastAsian::SIMPLIFIED),
            [(*b"smpl", 1)]
        );
        assert_eq!(
            east_asian(FontVariantEastAsian::TRADITIONAL),
            [(*b"trad", 1)]
        );
        assert_eq!(
            east_asian(FontVariantEastAsian::FULL_WIDTH),
            [(*b"fwid", 1)]
        );
        assert_eq!(
            east_asian(FontVariantEastAsian::PROPORTIONAL_WIDTH),
            [(*b"pwid", 1)]
        );
        assert_eq!(east_asian(FontVariantEastAsian::RUBY), [(*b"ruby", 1)]);

        let position = |value: FontVariantPosition| pairs(value.features(Features::NONE));
        assert_eq!(
            position(FontVariantPosition::Normal),
            Vec::<([u8; 4], u32)>::new()
        );
        assert_eq!(position(FontVariantPosition::Sub), [(*b"subs", 1)]);
        assert_eq!(position(FontVariantPosition::Super), [(*b"sups", 1)]);
    }

    #[test]
    fn variant_groups_combine_and_replace_by_keyword_group() {
        let numeric = FontVariantNumeric::TABULAR_NUMS.with(FontVariantNumeric::SLASHED_ZERO);
        assert!(numeric.contains(FontVariantNumeric::TABULAR_NUMS));
        assert!(numeric.contains(FontVariantNumeric::SLASHED_ZERO));

        let replaced = numeric.with(FontVariantNumeric::PROPORTIONAL_NUMS);
        assert!(replaced.contains(FontVariantNumeric::PROPORTIONAL_NUMS));
        assert!(!replaced.contains(FontVariantNumeric::TABULAR_NUMS));
        assert!(replaced.contains(FontVariantNumeric::SLASHED_ZERO));

        assert!(numeric.conflicts(FontVariantNumeric::PROPORTIONAL_NUMS));
        assert!(!numeric.conflicts(FontVariantNumeric::ORDINAL));
    }
}
