use std::fmt::Write as _;
use std::time::Instant;
use windows::core::Result;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;

fn walk(w: &IUIAutomationTreeWalker, el: &IUIAutomationElement, n: &mut u32, named: &mut u32) {
    *n += 1;
    unsafe {
        if let Ok(name) = el.CurrentName() { if !name.is_empty() { *named += 1; } }
        let mut c = w.GetFirstChildElement(el).ok();
        while let Some(ch) = c {
            if *n > 4000 { return; }
            walk(w, &ch, n, named);
            c = w.GetNextSiblingElement(&ch).ok();
        }
    }
}

fn main() -> Result<()> {
    let mut out = String::new();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let root = uia.GetRootElement()?;
        let w = uia.ControlViewWalker()?;
        writeln!(out, "arch={} dpi={}", std::env::consts::ARCH, GetDpiForSystem()).unwrap();
        for pass in 1..=2 {
            let mut c = w.GetFirstChildElement(&root).ok();
            while let Some(win) = c {
                let t = Instant::now();
                let (mut n, mut named) = (0u32, 0u32);
                walk(&w, &win, &mut n, &mut named);
                let r = win.CurrentBoundingRectangle()?;
                writeln!(out, "pass={} class={} fw={} rect={},{},{},{} nodes={} named={} ms={}", pass, win.CurrentClassName()?, win.CurrentFrameworkId()?, r.left, r.top, r.right - r.left, r.bottom - r.top, n, named, t.elapsed().as_millis()).unwrap();
                c = w.GetNextSiblingElement(&win).ok();
            }
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }
    std::fs::write("C:\\xware-probe\\rs.txt", out).unwrap();
    Ok(())
}
