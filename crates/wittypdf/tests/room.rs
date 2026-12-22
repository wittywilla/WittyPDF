// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! The program that draws, run as the module runs it: it draws, goes on after a page it can't, and ends when a page takes
//! more memory or time than it may, or when nobody asks any more.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use witty_pdf::Size;
use witty_pdf::draw::{Job, Said, answered};

fn start() -> Child {
    let mut c = Command::new(env!("CARGO_BIN_EXE_wittypdf"));
    c.arg("--draw-pages").env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(root) = std::env::var_os("SystemRoot") {
        c.env("SystemRoot", root);
    }
    c.spawn().unwrap()
}

/// What it answers; none when it ended.
fn ask(c: &mut Child, job: Job, page: &[u8]) -> Option<Result<Vec<u8>, witty_pdf::Error>> {
    let to = c.stdin.as_mut()?;
    to.write_all(&job.head(page.len())).and_then(|()| to.write_all(page)).and_then(|()| to.flush()).ok()?;
    let from = c.stdout.as_mut()?;
    let mut head = [0; 5];
    from.read_exact(&mut head).ok()?;
    Some(match answered(head) {
        Ok(len) => {
            let mut out = vec![0; len];
            from.read_exact(&mut out).ok()?;
            Ok(out)
        }
        Err(e) => Err(e),
    })
}

/// A page with this on it, and this object as `/X`.
fn page(says: &str, x: &str) -> Vec<u8> {
    let all = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> /XObject << /X 6 0 R >> >> >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{says}\nendstream", says.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        x.to_owned(),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = "xref\n0 7\n0000000000 65535 f \n".to_owned();
    for (n, o) in all.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", n + 1).bytes());
    }
    let start = out.len();
    out.extend(format!("{table}trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n").bytes());
    out
}

#[test]
fn it_draws_one_page_after_another_and_ends_with_its_input() {
    let mut c = start();
    let words = page("BT /F 20 Tf 20 60 Td (low tide) Tj ET", "null");
    assert!(ask(&mut c, Job::Picture(Size::Across(100)), &words).unwrap().unwrap().starts_with(&[0xff, 0xd8]));
    assert!(ask(&mut c, Job::Words, b"no page at all").unwrap().is_err());
    let said = Said::read(&ask(&mut c, Job::Words, &words).unwrap().unwrap()).unwrap();
    assert_eq!((said.text.as_str(), said.words.len()), ("low tide", 2));
    drop(c.stdin.take());
    assert!(c.wait().unwrap().success());
}

/// A page of a quarter of a million turned curves, each over the whole of it.
#[test]
fn a_page_that_never_ends_is_ended() {
    let mut says = String::new();
    for _ in 0..20_000 {
        says += "q 0.99 0.01 -0.01 0.99 0 0 cm 0 0 m 1 200 200 1 100 100 c 3 9 80 7 60 50 c h f* Q\n";
    }
    let says = says.repeat(12);
    let mut c = start();
    let began = Instant::now();
    // It may be drawn in time on a fast computer; it must not go on for longer than one page may.
    let _ = ask(&mut c, Job::Picture(Size::Side(4096)), &page(&says, "null"));
    assert!(began.elapsed() < Duration::from_secs(13), "{:?}", began.elapsed());
    let _ = c.kill();
    let _ = c.wait();
}

#[test]
fn a_page_that_takes_too_much_memory_ends_only_itself() {
    // It says it is 200,000 by 200,000 in colour.
    let huge = "<< /Type /XObject /Subtype /Image /Width 200000 /Height 200000 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Length 3 >>\nstream\nabc\nendstream";
    let mut c = start();
    let _ = ask(&mut c, Job::Picture(Size::Across(100)), &page("q 200 0 0 100 0 0 cm /X Do Q", huge));
    let _ = c.kill();
    let _ = c.wait();
    // Another room draws the next page.
    let mut c = start();
    assert!(ask(&mut c, Job::Picture(Size::Across(100)), &page("0 0 50 50 re f", "null")).unwrap().is_ok());
    drop(c.stdin.take());
    c.wait().unwrap();
}
