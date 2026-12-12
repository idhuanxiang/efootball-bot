//! Restricted CTC prefix search for short numeric crops. A skipped class
//! retains its probability mass: an illegible crop cannot become certain.
use std::collections::BTreeMap;

pub(super) fn beam(
    values: &[f32], steps: usize, classes: usize, time_major: bool, dict: &[String],
) -> Option<(String, f32)> {
    if !(1..=96).contains(&steps) || classes <= dict.len() || values.len() != steps * classes {
        return None;
    }
    let mut digits = Vec::new();
    for (i, text) in dict.iter().enumerate() {
        if let [digit @ b'0'..=b'9'] = text.as_bytes() {
            digits.push((i + 1, *digit));
        }
    }
    let mut paths = vec![(Vec::<u8>::new(), (1f32, 0f32))];
    for t in 0..steps {
        let at = |c: usize| values[if time_major { t * classes + c } else { c * steps + t }];
        let sum: f32 = (0..classes).map(at).sum();
        if !(0.998..=1.002).contains(&sum) || (0..classes).any(|c| !(0.0..=1.0).contains(&at(c))) {
            return None;
        }
        let mut next = BTreeMap::<Vec<u8>, (f32, f32)>::new();
        for (prefix, (blank, label)) in paths {
            next.entry(prefix.clone()).or_default().0 += (blank + label) * at(0);
            for &(index, digit) in &digits {
                let p = at(index);
                if p < 0.00001 { continue; }
                let repeated = prefix.last() == Some(&digit);
                if repeated { next.entry(prefix.clone()).or_default().1 += label * p; }
                if prefix.len() < 6 {
                    let mut extended = prefix.clone();
                    extended.push(digit);
                    next.entry(extended).or_default().1 += if repeated { blank } else { blank + label } * p;
                }
            }
        }
        paths = next.into_iter().collect();
        paths.sort_by(|(_, (a, b)), (_, (c, d))| (c + d).total_cmp(&(a + b)));
        paths.truncate(4);
    }
    let (best, (blank, label)) = paths.into_iter().next()?;
    let mass = blank + label;
    if best.is_empty() || mass < 0.85 { return None; }
    Some((String::from_utf8(best).ok()?, mass.min(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collapsed_paths_retain_blank_and_reject_non_digit_mass() {
        let dict = ["0".into(), "1".into(), "O".into()];
        let read = |row: &[f32]| beam(row, row.len()/4, 4, true, &dict);
        assert!(read(&[0., 0.1, 0., 0.9]).is_none());
        assert!(read(&[0., 0., 0., 0.]).is_none());
        assert_eq!(read(&[0.3,0.,0.7,0., 0.3,0.,0.7,0.]).unwrap().0, "1");
        let repeated = [0.,0.,1.,0., 1.,0.,0.,0., 0.,0.,1.,0.];
        assert_eq!(read(&repeated).unwrap().0, "11");
        let columns = [0.,1.,0., 0.,0.,0., 1.,0.,1., 0.,0.,0.];
        assert_eq!(beam(&columns, 3, 4, false, &dict), read(&repeated));
    }
}
