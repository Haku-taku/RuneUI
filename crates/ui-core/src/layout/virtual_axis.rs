//! Indexed virtualization geometry, independent of mounting and scrolling policy.

use std::ops::Range;

/// Invalid geometry cannot be represented as a reliable layout window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryError {
    InvalidDimensions,
    UnrepresentableExtent,
}

impl std::fmt::Display for GeometryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidDimensions => "virtual-axis dimensions are invalid",
            Self::UnrepresentableExtent => "virtual-axis extent exceeds layout precision",
        })
    }
}

impl std::error::Error for GeometryError {}

/// A fixed set of nonoverlapping item intervals with content insets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixedAxis {
    count: usize,
    item: f64,
    gap: f64,
    leading: f64,
    extent: f64,
}

/// True intersection and overscanned realization are separate half-open ranges.
#[derive(Clone, Debug, PartialEq)]
pub struct FixedAxisWindow {
    pub visible: Range<usize>,
    pub realized: Range<usize>,
    /// Content before the first realized item, including leading inset.
    pub before: f32,
    /// Content after the last realized item's end, including trailing inset.
    pub after: f32,
    pub extent: f32,
}

impl FixedAxis {
    pub fn new(
        count: usize,
        item_extent: f32,
        gap: f32,
        leading: f32,
        trailing: f32,
    ) -> Result<Self, GeometryError> {
        if !item_extent.is_finite()
            || item_extent <= 0.0
            || [gap, leading, trailing]
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(GeometryError::InvalidDimensions);
        }
        if count as u128 > (1u128 << 53) {
            return Err(GeometryError::UnrepresentableExtent);
        }
        let item = f64::from(item_extent);
        let gap = f64::from(gap);
        let leading = f64::from(leading);
        let extent = leading
            + count as f64 * item
            + count.saturating_sub(1) as f64 * gap
            + f64::from(trailing);
        if extent > f64::from(f32::MAX) {
            return Err(GeometryError::UnrepresentableExtent);
        }
        let axis = Self {
            count,
            item,
            gap,
            leading,
            extent,
        };
        if count > 0 {
            let start = axis.start(count - 1);
            if (start as f32) >= ((start + item) as f32)
                || (count > 1 && (axis.start(count - 2) as f32) >= (start as f32))
            {
                return Err(GeometryError::UnrepresentableExtent);
            }
        }
        Ok(axis)
    }

    pub fn extent(&self) -> f32 {
        self.extent as f32
    }

    /// Use the applied content offset, including any elastic displacement.
    pub fn window(
        &self,
        applied_offset: f32,
        viewport: f32,
        overscan: f32,
    ) -> Result<FixedAxisWindow, GeometryError> {
        if !applied_offset.is_finite()
            || !viewport.is_finite()
            || viewport < 0.0
            || !overscan.is_finite()
            || overscan < 0.0
        {
            return Err(GeometryError::InvalidDimensions);
        }
        let offset = f64::from(applied_offset);
        let viewport = f64::from(viewport);
        let overscan = f64::from(overscan);
        let visible = self.intersect(offset, offset + viewport, viewport > 0.0);
        let realized = self.intersect(
            offset - overscan,
            offset + viewport + overscan,
            viewport > 0.0,
        );
        let (before, after) = if realized.is_empty() {
            (0.0, self.extent)
        } else {
            (
                self.start(realized.start),
                (self.extent - self.start(realized.end - 1) - self.item).max(0.0),
            )
        };
        Ok(FixedAxisWindow {
            visible,
            realized,
            before: before as f32,
            after: after as f32,
            extent: self.extent(),
        })
    }

    fn intersect(&self, lower: f64, upper: f64, enabled: bool) -> Range<usize> {
        if !enabled || upper <= 0.0 || lower >= self.extent || self.count == 0 {
            return 0..0;
        }
        let pitch = self.item + self.gap;
        let first = (((lower - self.leading - self.item) / pitch).floor() + 1.0)
            .clamp(0.0, self.count as f64) as usize;
        let last = ((upper - self.leading) / pitch)
            .ceil()
            .clamp(0.0, self.count as f64) as usize;
        if first >= last {
            first..first
        } else {
            first..last
        }
    }

    fn start(&self, index: usize) -> f64 {
        self.leading + index as f64 * (self.item + self.gap)
    }
}

/// A persistent prefix index for exact or estimated variable item extents.
///
/// Clones share the index. Point updates copy only the search path, so immutable
/// geometry revisions keep logarithmic update and window lookup costs.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexedAxis {
    root: Option<std::rc::Rc<AxisNode>>,
    gap: f64,
    leading: f64,
    trailing: f64,
}

#[derive(Debug, PartialEq)]
struct AxisNode {
    count: usize,
    sum: f64,
    minimum: f64,
    estimated: usize,
    children: Option<(std::rc::Rc<AxisNode>, std::rc::Rc<AxisNode>)>,
}

impl AxisNode {
    fn uniform(count: usize, extent: f32) -> Option<std::rc::Rc<Self>> {
        match count {
            0 => None,
            1 => Some(Self::leaf(extent, false)),
            _ => {
                let left = Self::uniform(count / 2, extent)?;
                let right = if count % 2 == 0 {
                    left.clone()
                } else {
                    Self::uniform(count - count / 2, extent)?
                };
                Some(Self::branch(left, right))
            }
        }
    }

    fn leaf(extent: f32, exact: bool) -> std::rc::Rc<Self> {
        std::rc::Rc::new(Self {
            count: 1,
            sum: f64::from(extent),
            minimum: f64::from(extent),
            estimated: usize::from(!exact),
            children: None,
        })
    }

    fn branch(left: std::rc::Rc<Self>, right: std::rc::Rc<Self>) -> std::rc::Rc<Self> {
        std::rc::Rc::new(Self {
            count: left.count + right.count,
            sum: left.sum + right.sum,
            minimum: left.minimum.min(right.minimum),
            estimated: left.estimated + right.estimated,
            children: Some((left, right)),
        })
    }

    fn build(items: &[f32], exact: bool) -> Option<std::rc::Rc<Self>> {
        match items {
            [] => None,
            [extent] => Some(Self::leaf(*extent, exact)),
            _ => {
                let (left, right) = items.split_at(items.len() / 2);
                Some(Self::branch(
                    Self::build(left, exact)?,
                    Self::build(right, exact)?,
                ))
            }
        }
    }

    fn interval(&self, index: usize, gap: f64) -> Option<(f64, f64)> {
        if index >= self.count {
            return None;
        }
        match &self.children {
            None => Some((0.0, self.sum)),
            Some((left, right)) if index >= left.count => {
                let (start, extent) = right.interval(index - left.count, gap)?;
                Some((left.sum + left.count as f64 * gap + start, extent))
            }
            Some((left, _)) => left.interval(index, gap),
        }
    }

    fn exact(&self, index: usize) -> Option<bool> {
        if index >= self.count {
            return None;
        }
        match &self.children {
            None => Some(self.estimated == 0),
            Some((left, right)) if index >= left.count => right.exact(index - left.count),
            Some((left, _)) => left.exact(index),
        }
    }

    fn update(&self, index: usize, extent: f32, exact: bool) -> Option<std::rc::Rc<Self>> {
        if index >= self.count {
            return None;
        }
        match &self.children {
            None => Some(Self::leaf(extent, exact)),
            Some((left, right)) if index >= left.count => Some(Self::branch(
                left.clone(),
                right.update(index - left.count, extent, exact)?,
            )),
            Some((left, right)) => Some(Self::branch(
                left.update(index, extent, exact)?,
                right.clone(),
            )),
        }
    }

    fn first_ending_after(&self, position: f64, gap: f64) -> usize {
        match &self.children {
            None => usize::from(self.sum <= position),
            Some((left, right)) => {
                let end = left.sum + left.count.saturating_sub(1) as f64 * gap;
                if position < end {
                    left.first_ending_after(position, gap)
                } else {
                    left.count + right.first_ending_after(position - end - gap, gap)
                }
            }
        }
    }

    fn first_starting_at_or_after(&self, position: f64, gap: f64) -> usize {
        match &self.children {
            None => usize::from(position > 0.0),
            Some((left, right)) => {
                let start = left.sum + left.count as f64 * gap;
                if position <= start {
                    left.first_starting_at_or_after(position, gap)
                } else {
                    left.count + right.first_starting_at_or_after(position - start, gap)
                }
            }
        }
    }
}

impl IndexedAxis {
    pub fn new(
        extents: impl IntoIterator<Item = f32>,
        gap: f32,
        leading: f32,
        trailing: f32,
    ) -> Result<Self, GeometryError> {
        let extents: Vec<_> = extents.into_iter().collect();
        Self::from_extents(&extents, true, gap, leading, trailing)
    }

    pub fn estimated(
        count: usize,
        estimate: f32,
        gap: f32,
        leading: f32,
        trailing: f32,
    ) -> Result<Self, GeometryError> {
        if count > 16_777_216 {
            return Err(GeometryError::UnrepresentableExtent);
        }
        if !estimate.is_finite()
            || estimate <= 0.0
            || [gap, leading, trailing]
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(GeometryError::InvalidDimensions);
        }
        let axis = Self {
            root: AxisNode::uniform(count, estimate),
            gap: f64::from(gap),
            leading: f64::from(leading),
            trailing: f64::from(trailing),
        };
        axis.validate()?;
        Ok(axis)
    }

    fn from_extents(
        extents: &[f32],
        exact: bool,
        gap: f32,
        leading: f32,
        trailing: f32,
    ) -> Result<Self, GeometryError> {
        if [gap, leading, trailing]
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
            || extents
                .iter()
                .any(|value| !value.is_finite() || *value <= 0.0)
        {
            return Err(GeometryError::InvalidDimensions);
        }
        let axis = Self {
            root: AxisNode::build(extents, exact),
            gap: f64::from(gap),
            leading: f64::from(leading),
            trailing: f64::from(trailing),
        };
        axis.validate()?;
        Ok(axis)
    }

    fn validate(&self) -> Result<(), GeometryError> {
        let extent = self.total();
        let spacing = (extent as f32).next_up() - extent as f32;
        if extent > 16_777_216.0
            || self
                .root
                .as_ref()
                .is_some_and(|root| root.minimum < f64::from(spacing))
        {
            return Err(GeometryError::UnrepresentableExtent);
        }
        Ok(())
    }

    fn total(&self) -> f64 {
        self.leading
            + self.trailing
            + self.root.as_ref().map_or(0.0, |root| {
                root.sum + root.count.saturating_sub(1) as f64 * self.gap
            })
    }

    pub fn len(&self) -> usize {
        self.root.as_ref().map_or(0, |root| root.count)
    }
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }
    pub fn is_exact(&self) -> bool {
        self.root.as_ref().is_none_or(|root| root.estimated == 0)
    }
    pub fn extent(&self) -> f32 {
        self.total() as f32
    }

    pub fn interval(&self, index: usize) -> Option<(f32, f32)> {
        let (start, extent) = self.root.as_ref()?.interval(index, self.gap)?;
        Some(((self.leading + start) as f32, extent as f32))
    }

    pub fn is_measured(&self, index: usize) -> bool {
        self.root
            .as_ref()
            .and_then(|root| root.exact(index))
            .unwrap_or(false)
    }

    /// Preserve older geometry revisions while replacing one measured item.
    pub fn measured(&self, index: usize, extent: f32) -> Result<Self, GeometryError> {
        if !extent.is_finite() || extent <= 0.0 {
            return Err(GeometryError::InvalidDimensions);
        }
        let root = self
            .root
            .as_ref()
            .and_then(|root| root.update(index, extent, true))
            .ok_or(GeometryError::InvalidDimensions)?;
        let axis = Self {
            root: Some(root),
            ..self.clone()
        };
        axis.validate()?;
        Ok(axis)
    }

    pub fn window(
        &self,
        applied_offset: f32,
        viewport: f32,
        overscan: f32,
    ) -> Result<FixedAxisWindow, GeometryError> {
        if !applied_offset.is_finite()
            || !viewport.is_finite()
            || viewport < 0.0
            || !overscan.is_finite()
            || overscan < 0.0
        {
            return Err(GeometryError::InvalidDimensions);
        }
        let intersect = |extra: f32| {
            let Some(root) = &self.root else { return 0..0 };
            if viewport == 0.0 {
                return 0..0;
            }
            let lower = f64::from(applied_offset) - f64::from(extra) - self.leading;
            let upper =
                f64::from(applied_offset) + f64::from(viewport) + f64::from(extra) - self.leading;
            let first = root.first_ending_after(lower, self.gap);
            let last = root.first_starting_at_or_after(upper, self.gap);
            first..last.max(first)
        };
        let visible = intersect(0.0);
        let realized = intersect(overscan);
        let (before, after) = match (realized.clone().next(), realized.clone().next_back()) {
            (Some(first), Some(last)) => {
                let (before, _) = self
                    .interval(first)
                    .ok_or(GeometryError::InvalidDimensions)?;
                let (start, extent) = self
                    .interval(last)
                    .ok_or(GeometryError::InvalidDimensions)?;
                (before, (self.extent() - start - extent).max(0.0))
            }
            _ => (0.0, self.extent()),
        };
        Ok(FixedAxisWindow {
            visible,
            realized,
            before,
            after,
            extent: self.extent(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{FixedAxis, GeometryError};

    #[test]
    fn indexed_windows_match_intervals_and_measurements_preserve_old_revisions() {
        use super::IndexedAxis;
        let heights = [5.0, 30.0, 12.0, 7.0, 40.0, 1.0, 16.0];
        for count in [0, 1, heights.len()] {
            for gap in [0.0, 3.0] {
                let axis =
                    IndexedAxis::new(heights.iter().take(count).copied(), gap, 5.0, 9.0).unwrap();
                for offset in [-30.0, -4.0, 0.0, 5.0, 10.0, 11.0, 13.0, 47.0, 99.0, 200.0] {
                    for viewport in [0.0, 1.0, 8.0, 23.0] {
                        for overscan in [0.0, 6.0] {
                            let window = axis.window(offset, viewport, overscan).unwrap();
                            let expected = |extra| {
                                let mut start = 5.0;
                                heights
                                    .iter()
                                    .take(count)
                                    .enumerate()
                                    .filter_map(|(index, height)| {
                                        let intersects = viewport > 0.0
                                            && start < offset + viewport + extra
                                            && start + height > offset - extra;
                                        start += height + gap;
                                        intersects.then_some(index)
                                    })
                                    .collect::<Vec<_>>()
                            };
                            assert_eq!(window.visible.collect::<Vec<_>>(), expected(0.0));
                            assert_eq!(window.realized.collect::<Vec<_>>(), expected(overscan));
                        }
                    }
                }
            }
        }
        let estimate = IndexedAxis::estimated(7, 10.0, 3.0, 5.0, 9.0).unwrap();
        let measured = estimate.measured(2, 25.0).unwrap();
        assert_eq!(estimate.interval(3), Some((44.0, 10.0)));
        assert_eq!(measured.interval(3), Some((59.0, 10.0)));
        assert_eq!(measured.extent() - estimate.extent(), 15.0);
        assert!(!measured.is_exact());
        let exact = (0..7).fold(measured, |axis, index| axis.measured(index, 10.0).unwrap());
        assert!(exact.is_exact());
        assert_eq!(exact.extent(), estimate.extent());
        assert!(estimate.measured(7, 10.0).is_err());
        assert!(estimate.measured(0, f32::NAN).is_err());
    }

    #[test]
    fn fixed_windows_match_half_open_intersection_across_insets_gaps_and_overscan() {
        for count in [0usize, 1, 7] {
            for gap in [0.0, 3.0] {
                let axis = FixedAxis::new(count, 10.0, gap, 5.0, 9.0).unwrap();
                for offset in [-30.0, -4.0, 0.0, 5.0, 15.0, 16.0, 18.0, 47.0, 99.0] {
                    for viewport in [0.0, 1.0, 8.0, 23.0] {
                        for overscan in [0.0, 6.0] {
                            let window = axis.window(offset, viewport, overscan).unwrap();
                            let intersect = |extra: f32| {
                                (0..count)
                                    .filter(|index| {
                                        let start = 5.0 + *index as f32 * (10.0 + gap);
                                        viewport > 0.0
                                            && start < offset + viewport + extra
                                            && start + 10.0 > offset - extra
                                    })
                                    .collect::<Vec<_>>()
                            };
                            assert_eq!(window.visible.clone().collect::<Vec<_>>(), intersect(0.0));
                            assert_eq!(
                                window.realized.clone().collect::<Vec<_>>(),
                                intersect(overscan)
                            );
                            let realized_extent =
                                window.realized.clone().map(|_| 10.0).sum::<f32>()
                                    + window.realized.len().saturating_sub(1) as f32 * gap;
                            assert_eq!(
                                window.before + realized_extent + window.after,
                                axis.extent()
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(
            FixedAxis::new(2, 0.0, 0.0, 0.0, 0.0),
            Err(GeometryError::InvalidDimensions)
        );
        assert_eq!(
            FixedAxis::new(usize::MAX, 10.0, 0.0, 0.0, 0.0),
            Err(GeometryError::UnrepresentableExtent)
        );
        let axis = FixedAxis::new(7, 10.0, 0.0, 0.0, 0.0).unwrap();
        assert_eq!(
            axis.window(f32::NAN, 20.0, 0.0),
            Err(GeometryError::InvalidDimensions)
        );
    }
}
