//! Validate the exported graph before allocating image buffers or accepting boxes.
use super::Session;
use ort::value::{TensorElementType, ValueType};

fn tensor(value: &ValueType) -> Result<&[i64], String> {
    match value {
        ValueType::Tensor {
            ty: TensorElementType::Float32,
            shape,
            ..
        } => Ok(shape),
        _ => Err("YOLO 输入输出必须为 FP32 张量".into()),
    }
}

/// Validated detection-head layout descriptor for replaceable YOLO models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadLayout {
    EndToEndXyxy {
        rows_first: bool,
        proposals: usize,
    },
    ConventionalCxcywh {
        transposed: bool,
        proposals: usize,
        classes: usize,
    },
}

/// Model interface descriptor captured once during session validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    pub input_w: u32,
    pub input_h: u32,
    pub classes: usize,
    pub head: HeadLayout,
}

impl ModelSpec {
    #[must_use]
    pub fn describe(&self) -> String {
        let head = match self.head {
            HeadLayout::EndToEndXyxy {
                rows_first,
                proposals,
            } => {
                format!("end2end_xyxy(rows_first={rows_first},n={proposals})")
            }
            HeadLayout::ConventionalCxcywh {
                transposed,
                proposals,
                classes,
            } => {
                format!("conventional_cxcywh(transposed={transposed},n={proposals},c={classes})")
            }
        };
        format!(
            "input={}x{} classes={} head={head}",
            self.input_w, self.input_h, self.classes
        )
    }
}

pub(super) fn validate(
    session: &Session,
    classes: usize,
    end2end: Option<bool>,
) -> Result<ModelSpec, String> {
    let [input] = session.inputs() else {
        return Err("YOLO 需要单个图像输入".into());
    };
    let output = session.outputs().first().ok_or("YOLO 缺少输出")?;
    let head = declared_head(tensor(output.dtype())?, classes, end2end)?;
    let (input_w, input_h) = input_shape(tensor(input.dtype())?)?;
    Ok(ModelSpec {
        input_w,
        input_h,
        classes,
        head,
    })
}

fn input_shape(shape: &[i64]) -> Result<(u32, u32), String> {
    match shape {
        [1, 3, h, w] if (1..=4096).contains(h) && (1..=4096).contains(w) => {
            Ok((*w as u32, *h as u32))
        }
        _ => Err(format!(
            "YOLO 需要固定 [1,3,H,W] 输入，宽高不超过 4096，实际 {shape:?}"
        )),
    }
}

/// Legacy nine-class graphs keep the historical six-column precedence, including
/// the deliberate [1,6,6] rows-first interpretation. A candidate with ambiguous
/// dimensions must declare end2end rather than silently interpreting scores as IDs.
fn declared_head(
    shape: &[i64],
    classes: usize,
    end2end: Option<bool>,
) -> Result<HeadLayout, String> {
    let mismatch = || format!("YOLO 输出与 {classes} 类不匹配，实际 {shape:?}");
    let [1, a, b] = shape else {
        return Err(mismatch());
    };
    let (d1, d2) = (
        usize::try_from(*a).map_err(|_| mismatch())?,
        usize::try_from(*b).map_err(|_| mismatch())?,
    );
    if d1 == 0 || d2 == 0 || d1.checked_mul(d2).is_none() {
        return Err(mismatch());
    }
    let has_e2e = d1 == 6 || d2 == 6;
    let attrs = 4usize.checked_add(classes).ok_or_else(mismatch)?;
    let has_conv = classes > 0 && (d1 == attrs || d2 == attrs);
    let is_e2e = if classes != 16 {
        has_e2e
    } else {
        match end2end {
            Some(true) if has_e2e => true,
            Some(false) if has_conv => false,
            Some(_) => return Err(format!("YOLO end2end 元数据与输出形状不一致：{shape:?}")),
            None if has_e2e && has_conv => {
                return Err(format!(
                    "十六类 YOLO 输出形状有歧义，请明确 end2end：{shape:?}"
                ));
            }
            None => has_e2e,
        }
    };
    if is_e2e {
        if classes == 16 && d1 == 6 && d2 == 6 {
            return Err(format!("十六类 YOLO 端到端输出方向有歧义：{shape:?}"));
        }
        let rows_first = d1 == 6;
        let proposals = if rows_first { d2 } else { d1 };
        Ok(HeadLayout::EndToEndXyxy {
            rows_first,
            proposals,
        })
    } else if has_conv {
        if classes == 16 && d1 == attrs && d2 == attrs {
            return Err(format!("十六类 YOLO 常规输出方向有歧义：{shape:?}"));
        }
        let transposed = d1 != attrs;
        let proposals = if transposed { d1 } else { d2 };
        Ok(HeadLayout::ConventionalCxcywh {
            transposed,
            proposals,
            classes,
        })
    } else {
        Err(mismatch())
    }
}

impl HeadLayout {
    /// The runtime output must match the fixed shape validated at session load.
    pub(super) fn matches_output(self, shape: &[i64]) -> bool {
        let (d1, d2) = match self {
            Self::EndToEndXyxy {
                rows_first: true,
                proposals,
            } => (6, proposals),
            Self::EndToEndXyxy {
                rows_first: false,
                proposals,
            } => (proposals, 6),
            Self::ConventionalCxcywh {
                transposed: true,
                proposals,
                classes,
            } => (proposals, 4 + classes),
            Self::ConventionalCxcywh {
                transposed: false,
                proposals,
                classes,
            } => (4 + classes, proposals),
        };
        shape == [1, d1 as i64, d2 as i64]
    }
}

#[cfg(test)]
fn output_head(shape: &[i64], classes: usize) -> Result<HeadLayout, String> {
    declared_head(shape, classes, None)
}

#[cfg(test)]
fn output_shape(shape: &[i64], classes: usize) -> Result<(), String> {
    output_head(shape, classes).map(|_| ())
}

#[test]
fn candidate_head_uses_export_metadata_to_disambiguate() {
    let shape = [1, 6, 20];
    assert!(declared_head(&shape, 16, None).is_err());
    assert_eq!(
        declared_head(&shape, 16, Some(false)).unwrap(),
        HeadLayout::ConventionalCxcywh {
            transposed: true,
            proposals: 6,
            classes: 16
        }
    );
    assert_eq!(
        declared_head(&shape, 16, Some(true)).unwrap(),
        HeadLayout::EndToEndXyxy {
            rows_first: true,
            proposals: 20
        }
    );
    assert!(declared_head(&[1, 20, 1], 16, Some(true)).is_err());
    assert!(declared_head(&[1, 6, 6], 16, Some(true)).is_err());
    assert!(declared_head(&[1, 20, 20], 16, Some(false)).is_err());
    let valid = declared_head(&[1, 20, 7], 16, None).unwrap();
    assert!(valid.matches_output(&[1, 20, 7]));
    assert!(!valid.matches_output(&[1, 7, 20]));
}

#[test]
fn yolo_accepts_both_heads_and_rejects_invalid_exports() {
    assert_eq!(input_shape(&[1, 3, 384, 640]).unwrap(), (640, 384));
    assert_eq!(input_shape(&[1, 3, 640, 640]).unwrap(), (640, 640));
    for bad in [
        [1, 3, -1, 640],
        [1, 640, 640, 3],
        [2, 3, 640, 640],
        [1, 3, 8192, 8192],
    ] {
        assert!(input_shape(&bad).is_err());
    }
    assert_eq!(
        output_head(&[1, 13, 8400], 9).unwrap(),
        HeadLayout::ConventionalCxcywh {
            transposed: false,
            proposals: 8400,
            classes: 9
        }
    );
    assert_eq!(
        output_head(&[1, 8400, 13], 9).unwrap(),
        HeadLayout::ConventionalCxcywh {
            transposed: true,
            proposals: 8400,
            classes: 9
        }
    );
    assert_eq!(
        output_head(&[1, 300, 6], 9).unwrap(),
        HeadLayout::EndToEndXyxy {
            rows_first: false,
            proposals: 300
        }
    );
    assert_eq!(
        output_head(&[1, 6, 300], 9).unwrap(),
        HeadLayout::EndToEndXyxy {
            rows_first: true,
            proposals: 300
        }
    );
    for shape in [[1, 13, 8400], [1, 8400, 13], [1, 300, 6], [1, 6, 300]] {
        assert!(output_shape(&shape, 9).is_ok());
    }
    for bad in [[1, 84, 8400], [2, 13, 8400], [1, 0, 6], [1, 13, -1]] {
        assert!(output_shape(&bad, 9).is_err());
    }
    assert!(output_shape(&[1, 13], 9).is_err());
}
