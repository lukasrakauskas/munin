use crate::state::State;
use rune::{Env, Ime, Key, KeyEvent, Runtime};
use std::time::Instant;

const FRAME: f64 = 1.0 / 120.0;
const BUDGET_MS: f64 = 1000.0 / 120.0;

fn note(bytes: usize) -> String {
    let mut out = String::new();
    let mut section = 0;
    while out.len() < bytes {
        out.push_str(&format!(
            "## Section {section}\n\nSome **bold** text with *emphasis*, `code`, a [link](https://example.com/{section}) and #tag{}. Lorem ipsum dolor sit amet, consectetur adipiscing elit.\n\n- item **one**\n- [ ] task {section}\n\n> quote {section}\n\n",
            section % 9
        ));
        if section % 10 == 0 {
            out.push_str("```rust\nfn main() { println!(\"hi\"); }\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n");
        }
        section += 1;
    }
    out
}

fn p95(runtime: &mut Runtime<State>, mut step: impl FnMut(&mut Runtime<State>)) -> f64 {
    let mut times: Vec<f64> = (0..60)
        .map(|_| {
            let start = Instant::now();
            step(runtime);
            runtime.frame(FRAME);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    let max = times.iter().copied().fold(0.0, f64::max);
    times.sort_by(f64::total_cmp);
    print!("p50 {:.2} max {max:.2} ", times[times.len() / 2]);
    times[times.len() * 95 / 100]
}

fn settle(runtime: &mut Runtime<State>) {
    for _ in 0..30 {
        runtime.frame(FRAME);
    }
    let start = Instant::now();
    runtime.update(crate::visible::measure);
    runtime.frame(FRAME);
    println!("measure: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0);
    for _ in 0..30 {
        runtime.frame(FRAME);
    }
}

fn open(bytes: usize) -> (tempfile::TempDir, Runtime<State>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("note.md"), note(bytes)).unwrap();
    let mut state = State::restore(Some(dir.path().into()), Some("note.md".into()));
    let recovery = dir.path().join("recovery.json");
    state.configure_recovery(recovery);
    state.edit.focused = true;
    state.edit.set_caret(20);
    let env = Env {
        system_dark: false,
        scale: 2.0,
    };
    let mut runtime = Runtime::new(state, crate::view, (1200.0, 900.0), env);
    settle(&mut runtime);
    (dir, runtime)
}

#[test]
#[ignore = "timing test: cargo test --release frame_tests -- --ignored --test-threads=1 --nocapture"]
fn editing_takes_1_ms_and_scrolling_fits_a_120_fps_frame() {
    let mut slow = Vec::new();
    let mut check = |name: &str, budget: f64, ms: f64| {
        println!("{name}: p95 {ms:.2} ms of {budget:.2} ms");
        if ms > budget {
            slow.push(format!("{name}: {ms:.2} ms"));
        }
    };
    for bytes in [20_000, 100_000, 500_000, 1_000_000] {
        let kb = bytes / 1000;
        let editing = if bytes <= 100_000 { 1.0 } else { BUDGET_MS };
        let (_dir, mut runtime) = open(bytes);
        check(
            &format!("typing, {kb} kB"),
            editing,
            p95(&mut runtime, |rt| rt.ime(Ime::Commit("x".into()))),
        );
        check(
            &format!("moving the caret, {kb} kB"),
            editing,
            p95(&mut runtime, |rt| {
                rt.key(KeyEvent {
                    key: Key::Down,
                    mods: Default::default(),
                });
            }),
        );
    }
    for bytes in [100_000, 500_000, 1_000_000] {
        let (_dir, mut runtime) = open(bytes);
        let kb = bytes / 1000;
        let height = runtime.presented("input").unwrap().0[3];
        check(
            &format!("fast scrolling, {kb} kB"),
            BUDGET_MS,
            p95(&mut runtime, |rt| rt.wheel(700.0, 500.0, -900.0)),
        );
        check(
            &format!("scrolling through the whole note, {kb} kB"),
            BUDGET_MS,
            p95(&mut runtime, |rt| rt.wheel(700.0, 500.0, -height / 60.0)),
        );
        check(
            &format!("background update, {kb} kB"),
            BUDGET_MS,
            p95(&mut runtime, |rt| rt.update(|_, _| {})),
        );
    }
    assert!(slow.is_empty(), "over budget: {slow:?}");
}
