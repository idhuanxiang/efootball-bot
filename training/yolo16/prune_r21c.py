"""Build a ten-class research candidate from the pinned R21c artifact, offline only."""
import argparse
import ast
import hashlib
from pathlib import Path

import onnx
from onnx import numpy_helper


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory outside this checkout")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    if args.output.resolve().is_relative_to(root):
        parser.error("choose a new directory outside the checkout")
    path = root / "src/EfootballBot/models/yolo"
    raw = (path / "yolo26n.onnx").read_bytes()
    if hashlib.sha256(raw).hexdigest() != "9768da6c1c610b29c57f9edc37191c747be35083f785eeb12b8a120f7449275f":
        raise ValueError("expected pinned R21c")
    model = onnx.load_model_from_string(raw)
    labels = (path / "classes.txt").read_text(encoding="utf-8-sig").splitlines()
    names = next(p for p in model.metadata_props if p.key == "names")
    if ast.literal_eval(names.value) != dict(enumerate(labels)) or labels[-1] != "skip_prompt":
        raise ValueError("class contract mismatch")
    names.value = str(dict(enumerate(labels[:-1])))
    graph = model.graph
    weights = {w.name: w for w in graph.initializer}
    nodes = {n.name: n for n in graph.node}
    for level in range(3):
        for key in ("weight", "bias"):
            w = weights[f"model.23.cv3.{level}.2.{key}"]
            w.CopyFrom(numpy_helper.from_array(numpy_helper.to_array(w)[:10].copy(), w.name))
        tensor = nodes[f"/model.23/Constant_{3 + level}"].attribute[0].t
        shape = numpy_helper.to_array(tensor).copy()
        if shape.tolist() != [1, 11, -1]:
            raise ValueError("unexpected reshape")
        shape[1] = 10
        tensor.CopyFrom(numpy_helper.from_array(shape))
    del graph.value_info[:]
    graph.output[0].type.tensor_type.shape.dim[1].dim_value = 14
    model = onnx.shape_inference.infer_shapes(model, strict_mode=True)
    onnx.checker.check_model(model, full_check=True)
    args.output.mkdir(parents=True, exist_ok=False)
    onnx.save(model, args.output / "yolo26n.onnx")
    (args.output / "classes.txt").write_text("\n".join(labels[:-1]) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
