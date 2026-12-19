use v2_vision::{Vision, VisionOptions, Frame, Ep, load_image_bgra};
use std::{path::Path,time::Instant};
fn main(){
let root=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
if std::env::args().any(|arg| arg == "--startup") {
    use v2_vision::inference_selection::{startup_sample, calibrate};
    let sample = startup_sample().unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    println!("{:?}", calibrate(&root.join("src/EfootballBot/models"), &VisionOptions::default(), &sample, true, true, &stop));
    return;
}
let frames=["weekly/weekly_event_home.png","myleague_gp_reward_popup.png","weekly/weekly_events_list.png"].map(|file|{
let (bgra,w,h)=load_image_bgra(&root.join("tests/EfootballBot.Tests/TestData").join(file)).unwrap();
Frame{bgra,w,h,stride:w*4,dbg:String::new()}
});
let mut baseline=vec![];
for device in std::iter::once(None).chain(v2_vision::dml_adapters().into_iter().filter(|a| !matches!(a.kind,"virtual"|"software")).map(|a|Some(a.index))){
let ep=if device.is_some(){Ep::Dml}else{Ep::Cpu};
let mut v=Vision::from_models_dir(root.join("src/EfootballBot/models"),Ep::Cpu,VisionOptions{ocr_ep:ep,ocr_device:device,..Default::default()}).unwrap();
println!("device {:?} actual {:?} {:?}",device,v.ocr_ep,v.ocr_adapter_name);
if v.ocr_ep!=Some(ep){continue}
let mut costs=vec![];let mut same=0;
for i in 0..15{
let start=Instant::now();
let words=v.recognize_frame(&frames[i%3].as_bgra(),false).unwrap();
let ms=start.elapsed().as_secs_f64()*1000.;
let t=v.ocr_timings().unwrap();
let labels:Vec<_>=words.into_iter().map(|w|w.text).collect();
if device.is_none() && i<3{baseline.push(labels.clone());}
if labels==baseline[i%3]{same+=1}
println!("frame {i} {ms:.1} det {:.1} rec {:.1}",t.detect.as_secs_f64()*1000.,t.recognize.as_secs_f64()*1000.);
if i>=3{costs.push(ms)}
}
costs.sort_by(f64::total_cmp);println!("warm median {:.2} max {:.2} same {same}/15",(costs[5]+costs[6])/2.,costs[11]);
}}
