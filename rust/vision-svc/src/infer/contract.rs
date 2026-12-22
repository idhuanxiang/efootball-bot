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
    EndToEndXyxy { rows_first: bool, proposals: usize },
    ConventionalCxcywh { transposed: bool, proposals: usize, classes: usize },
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
            HeadLayout::EndToEndXyxy { rows_first, proposals } => {
                format!("end2end_xyxy(rows_first={rows_first},n={proposals})")
            }
            HeadLayout::ConventionalCxcywh { transposed, proposals, classes } => {
                format!("conventional_cxcywh(transposed={transposed},n={proposals},c={classes})")
            }
        };
        format!("input={}x{} classes={} head={head}", self.input_w, self.input_h, self.classes)
    }
}

pub(super) fn validate(session: &Session, classes: usize) -> Result<ModelSpec, String> {
    let [input] = session.inputs() else {
        return Err("YOLO 需要单个图像输入".into());
    };
    let output = session.outputs().first().ok_or("YOLO 缺少输出")?;
    let head = output_head(tensor(output.dtype())?, classes)?;
    let (input_w, input_h) = input_shape(tensor(input.dtype())?)?;
    Ok(ModelSpec { input_w, input_h, classes, head })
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

pub(super) fn output_head(shape: &[i64], classes: usize) -> Result<HeadLayout, String> {
    match shape {
        [1, a, b] if *a > 0 && *b > 0 => {
            let (d1, d2) = (*a as usize, *b as usize);
            if d1 == 6 || d2 == 6 {
                let rows_first = d1 == 6;
                let proposals = if rows_first { d2 } else { d1 };
                Ok(HeadLayout::EndToEndXyxy { rows_first, proposals })
            } else if classes > 0 && (d1 == 4 + classes || d2 == 4 + classes) {
                let transposed = d1 != 4 + classes && d2 == 4 + classes;
                let proposals = if transposed { d1 } else { d2 };
                Ok(HeadLayout::ConventionalCxcywh { transposed, proposals, classes })
            } else {
                Err(format!("YOLO 输出与 {classes} 类不匹配，实际 {shape:?}"))
            }
        }
        _ => Err(format!("YOLO 输出与 {classes} 类不匹配，实际 {shape:?}")),
    }
}

pub(super) fn output_shape(shape: &[i64], classes: usize) -> Result<(), String> {
    output_head(shape, classes).map(|_| ())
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
        HeadLayout::ConventionalCxcywh { transposed: false, proposals: 8400, classes: 9 }
    );
    assert_eq!(
        output_head(&[1, 8400, 13], 9).unwrap(),
        HeadLayout::ConventionalCxcywh { transposed: true, proposals: 8400, classes: 9 }
    );
    assert_eq!(
        output_head(&[1, 300, 6], 9).unwrap(),
        HeadLayout::EndToEndXyxy { rows_first: false, proposals: 300 }
    );
    assert_eq!(
        output_head(&[1, 6, 300], 9).unwrap(),
        HeadLayout::EndToEndXyxy { rows_first: true, proposals: 300 }
    );
    for shape in [[1, 13, 8400], [1, 8400, 13], [1, 300, 6], [1, 6, 300]] {
        assert!(output_shape(&shape, 9).is_ok());
    }
    for bad in [[1, 84, 8400], [2, 13, 8400], [1, 0, 6], [1, 13, -1]] {
        assert!(output_shape(&bad, 9).is_err());
    }
    assert!(output_shape(&[1, 13], 9).is_err());
}
