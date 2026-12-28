//! The window of a VOI LUT step, and the functions there are for it (PS3.3 §C.11.2.1.2,
//! §C.11.2.1.3).

use std::fmt;

/// How a [`Window`] maps the values in it to grays: VOI LUT Function (0028,1056) (PS3.3
/// §C.11.2.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum VoiLutFunction {
    /// `LINEAR`, which also holds where the attribute is absent: a line from the value `center -
    /// 0.5 - (width - 1) / 2`, the lowest output, to `center - 0.5 + (width - 1) / 2`, the highest
    /// (PS3.3 §C.11.2.1.2.1). It is meant for integers: a width of 256 covers 256 of them.
    #[default]
    Linear,
    /// `LINEAR_EXACT`: a line from `center - width / 2` to `center + width / 2` (PS3.3
    /// §C.11.2.1.3.2).
    LinearExact,
    /// `SIGMOID`: `1 / (1 + exp(-4 (x - center) / width))` of the output range (PS3.3
    /// §C.11.2.1.3.1). It never quite reaches the lowest and the highest output.
    Sigmoid,
}

impl VoiLutFunction {
    /// The function `code` names, a Defined Term of the attribute, without the padding around it;
    /// `None` for another.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::VoiLutFunction;
    ///
    /// assert_eq!(VoiLutFunction::from_code("SIGMOID "), Some(VoiLutFunction::Sigmoid));
    /// assert_eq!(VoiLutFunction::from_code("CUBIC"), None);
    /// ```
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim_matches([' ', '\0']) {
            "LINEAR" => Some(Self::Linear),
            "LINEAR_EXACT" => Some(Self::LinearExact),
            "SIGMOID" => Some(Self::Sigmoid),
            _ => None,
        }
    }

    /// The Defined Term.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linear => "LINEAR",
            Self::LinearExact => "LINEAR_EXACT",
            Self::Sigmoid => "SIGMOID",
        }
    }
}

/// The Defined Term ([`as_str`](VoiLutFunction::as_str)).
impl fmt::Display for VoiLutFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which values are shown over the whole range of grays: Window Center (0028,1050), Window Width
/// (0028,1051) and VOI LUT Function (0028,1056) (PS3.3 §C.11.2). Values below it are shown as the
/// lowest output, values above it as the highest.
///
/// The values are those after the rescale or the Modality LUT, such as Hounsfield Units.
///
/// A window is always one that can be applied: center and width are finite, and the width is at
/// least 1 for `LINEAR` and above 0 for the others.
///
/// # Examples
/// ```
/// use dcmkit::codecs::{VoiLutFunction, Window, WindowError};
///
/// let bone = Window::linear(300.0, 1500.0)?;
/// assert_eq!((bone.center(), bone.width()), (300.0, 1500.0));
/// assert_eq!(bone.function(), VoiLutFunction::Linear);
/// assert!(Window::linear(300.0, 0.5).is_err());
/// assert!(Window::new(300.0, 0.5, VoiLutFunction::LinearExact).is_ok());
/// # Ok::<(), WindowError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    center: f64,
    width: f64,
    function: VoiLutFunction,
}

impl Window {
    /// The window of `width` around `center`, applied with `function`.
    ///
    /// # Errors
    /// - [`WindowError::NotFinite`] if one of the numbers is infinite or no number;
    /// - [`WindowError::Width`] for a width below 1 with `LINEAR` (PS3.3 §C.11.2.1.2.1), and for one
    ///   of 0 or less with another function (PS3.3 §C.11.2.1.3).
    pub fn new(center: f64, width: f64, function: VoiLutFunction) -> Result<Self, WindowError> {
        if !center.is_finite() || !width.is_finite() {
            return Err(WindowError::NotFinite { center, width });
        }
        let wide_enough = match function {
            VoiLutFunction::Linear => width >= 1.0,
            VoiLutFunction::LinearExact | VoiLutFunction::Sigmoid => width > 0.0,
        };
        if !wide_enough {
            return Err(WindowError::Width { width, function });
        }
        Ok(Self {
            center,
            width,
            function,
        })
    }

    /// [`new`](Self::new) with [`VoiLutFunction::Linear`], the common one.
    ///
    /// # Errors
    /// Those of [`new`](Self::new).
    pub fn linear(center: f64, width: f64) -> Result<Self, WindowError> {
        Self::new(center, width, VoiLutFunction::Linear)
    }

    /// The window that shows `low` as the lowest output and `high`, not below it, as the highest,
    /// both finite.
    ///
    /// For one value alone it is a threshold just above it, which PS3.3 §C.11.2.1.2.1 gives for the
    /// lowest and the highest value used if they are the same: `LINEAR` of width 1, the value the
    /// lowest output.
    pub(super) fn over(low: f64, high: f64) -> Self {
        if low < high {
            return Self {
                // Halved first: the sum of two finite numbers can be infinite, and so can the
                // difference.
                center: low / 2.0 + high / 2.0,
                width: (high - low).min(f64::MAX),
                function: VoiLutFunction::LinearExact,
            };
        }
        let center = low + 0.5;
        Self {
            // Where rounding puts the threshold below the value, one further up.
            center: if low <= center - 0.5 {
                center
            } else {
                low + 1.0
            },
            width: 1.0,
            function: VoiLutFunction::Linear,
        }
    }

    /// Window Center (0028,1050): the value in the middle.
    #[must_use]
    pub const fn center(&self) -> f64 {
        self.center
    }

    /// Window Width (0028,1051).
    #[must_use]
    pub const fn width(&self) -> f64 {
        self.width
    }

    /// VOI LUT Function (0028,1056).
    #[must_use]
    pub const fn function(&self) -> VoiLutFunction {
        self.function
    }

    /// The output for `x`, which is a number, from 0 to 255.
    #[inline]
    pub(super) fn output(&self, x: f64) -> f64 {
        let Self {
            center: c,
            width: w,
            function,
        } = *self;
        let y = match function {
            VoiLutFunction::Linear => {
                if x <= c - 0.5 - (w - 1.0) / 2.0 {
                    0.0
                } else if x > c - 0.5 + (w - 1.0) / 2.0 {
                    HIGHEST
                } else {
                    line(x - (c - 0.5), w - 1.0)
                }
            }
            VoiLutFunction::LinearExact => {
                if x <= c - w / 2.0 {
                    0.0
                } else if x > c + w / 2.0 {
                    HIGHEST
                } else {
                    line(x - c, w)
                }
            }
            VoiLutFunction::Sigmoid => HIGHEST / (1.0 + (-4.0 * ((x - c) / w)).exp()),
        };
        // Within the window rounding may lead out of the range, by little, or, where a bound of the
        // window is beyond the finite numbers, by much.
        y.clamp(0.0, HIGHEST)
    }
}

/// The highest output.
const HIGHEST: f64 = 255.0;

/// `(from_center / width + 0.5) * 255`, which PS3.3 §C.11.2.1.2.1 has for a value within the window.
///
/// Multiplied before it is divided, so that an output that is a whole number or halfway between two
/// comes out as exactly that for integers: a tenth, say, is no `f64`.
#[inline]
fn line(from_center: f64, width: f64) -> f64 {
    let scaled = from_center * HIGHEST;
    let from_middle = if scaled.is_finite() {
        scaled / width
    } else {
        from_center / width * HIGHEST
    };
    from_middle + HIGHEST / 2.0
}

/// Why there is no [`Window`] of these numbers.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum WindowError {
    /// The center or the width is infinite or no number.
    #[error("a window of center {center} and width {width} is not finite")]
    NotFinite {
        /// The center.
        center: f64,
        /// The width.
        width: f64,
    },

    /// The width is too small for the function: below 1 for `LINEAR` (PS3.3 §C.11.2.1.2.1), 0 or
    /// less for the others (PS3.3 §C.11.2.1.3).
    #[error("a window of width {width} is too narrow for {function}, which takes {}", least(*function))]
    Width {
        /// The width.
        width: f64,
        /// The function.
        function: VoiLutFunction,
    },
}

fn least(function: VoiLutFunction) -> &'static str {
    match function {
        VoiLutFunction::Linear => "1 or more",
        VoiLutFunction::LinearExact | VoiLutFunction::Sigmoid => "more than 0",
    }
}
