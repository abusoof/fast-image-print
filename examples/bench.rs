//! Measures what somebody in front of the window waits for:
//! `cargo run --release --no-default-features --example bench -- <folder> [threads] [file.pdf] [then]`
//!
//! Without a file it stops at the pictures in the list. With one it prints the photos as soon as
//! they are added, or, with `then`, when all of them can be seen. They go to the printer of Windows
//! that writes such files.

use fast_image_print::batch::{Batch, preview};
use fast_image_print::decode::Source;
use fast_image_print::detect;
use fast_image_print::print::{Job, PrintOptions, Progress, run};
use fast_image_print::shell::expand;
use fast_image_print::workers::{Workers, step_back};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;

fn main() {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let folder = PathBuf::from(given.first().expect("a folder with photos"));
    let threads = given.get(1).map_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()), |n| n.parse().unwrap());
    let start = Instant::now();
    let passed = move || start.elapsed().as_secs_f32();
    let _ = rayon::ThreadPoolBuilder::new().start_handler(|_| step_back()).build_global();
    let workers = Arc::new(Workers::new(threads));
    workers.later(detect::prepare);

    let mut batch = Batch::default();
    let work = batch.add(expand(&[folder]).into_iter().map(Source::File).collect());
    let count = work.len();
    let batch = Arc::new(batch);
    let (tell, told) = channel();
    for work in work {
        let (batch, again, tell) = (batch.clone(), workers.clone(), tell.clone());
        workers.later(move || {
            work.run();
            let i = batch.index(work.id).unwrap();
            // As in the window: the picture is drawn as soon as something is known about a photo.
            again.now(move || {
                if let (Some(Ok(known)), Some(edit)) = (batch.items[i].study.known(), batch.edit(i)) {
                    preview(&batch.items[i].source, &known, &edit, 275, 342).unwrap();
                }
                tell.send(passed()).unwrap();
            });
        });
    }
    drop(tell);
    println!("{count} photos, {threads} threads");
    match given.get(2) {
        None => pictures(&told),
        Some(file) if given.get(3).is_some_and(|g| g == "then") => {
            pictures(&told);
            let start = Instant::now();
            print(&batch, file.into(), &move || start.elapsed().as_secs_f32());
        }
        Some(file) => std::thread::scope(|s| {
            s.spawn(move || pictures(&told));
            print(&batch, file.into(), &passed);
        }),
    }
    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, size_of_val(&memory) as u32) }.unwrap();
    println!("memory at most: {} MB", memory.PeakWorkingSetSize >> 20);
}

fn pictures(told: &Receiver<f32>) {
    let times: Vec<f32> = told.iter().collect();
    println!("pictures in the list: first {:.2} s, half {:.2} s, all {:.2} s", times[0], times[times.len() / 2], times[times.len() - 1]);
}

fn print(batch: &Batch, file: PathBuf, passed: &dyn Fn() -> f32) {
    let photos = batch.to_print();
    let options = PrintOptions { printer: "Microsoft Print to PDF".into(), paper: Some(9), ..Default::default() };
    let never = AtomicBool::new(false);
    let photo = |i: usize| photos[i].photo(&never);
    let _ = std::fs::remove_file(&file);
    let job = Job { title: "bench".into(), options: &options, count: photos.len(), photo: &photo, output: Some(file) };
    let times = RefCell::new(Vec::new());
    let done = run(&job, &never, &|p: Progress| {
        if p.done > times.borrow().len() {
            times.borrow_mut().push(passed());
        }
    });
    let (times, sent) = (times.into_inner(), passed());
    println!("pages at the printer: first {:.2} s, half {:.2} s, all {sent:.2} s, {:?}", times[0], times[times.len() / 2], done.unwrap());
}
