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

pub(super) fn validate(session: &Session, classes: usize) -> Result<(u32, u32), String> {
    let [input] = session.inputs() else {
        return Err("YOLO 需要单个图像输入".into());
    };
    let output = session.outputs().first().ok_or("YOLO 缺少输出")?;
    output_shape(tensor(output.dtype())?, classes)?;
    input_shape(tensor(input.dtype())?)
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

pub(super) fn output_shape(shape: &[i64], classes: usize) -> Result<(), String> {
    let attrs = |x: i64| x == 6 || (classes > 0 && x == 4 + classes as i64);
    match shape {
        [1, a, b] if *a > 0 && *b > 0 && (attrs(*a) || attrs(*b)) => Ok(()),
        _ => Err(format!("YOLO 输出与 {classes} 类不匹配，实际 {shape:?}")),
    }
}

#[test]
fn yolo_accepts_both_heads_and_rejects_invalid_exports() {
    assert_eq!(input_shape(&[1, 3, 384, 640]).unwrap(), (640, 384));
    for bad in [
        [1, 3, -1, 640],
        [1, 640, 640, 3],
        [2, 3, 640, 640],
        [1, 3, 8192, 8192],
    ] {
        assert!(input_shape(&bad).is_err());
    }
    for shape in [[1, 13, 8400], [1, 8400, 13], [1, 300, 6], [1, 6, 300]] {
        assert!(output_shape(&shape, 9).is_ok());
    }
    for bad in [[1, 84, 8400], [2, 13, 8400], [1, 0, 6], [1, 13, -1]] {
        assert!(output_shape(&bad, 9).is_err());
    }
    assert!(output_shape(&[1, 13], 9).is_err());
}
