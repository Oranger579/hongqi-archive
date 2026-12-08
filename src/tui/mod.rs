mod app;
mod view;

use crate::{citation, search::SearchClient};
use app::{App, Focus};
use base64::{Engine, engine::general_purpose::STANDARD};
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    error::Error,
    io::{self, IsTerminal, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

struct TerminalSession {
    alternate: bool,
}

impl TerminalSession {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut session = Self { alternate: false };
        session.show_tui()?;
        Ok(session)
    }

    fn show_tui(&mut self) -> io::Result<()> {
        self.alternate = true;
        execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)
    }

    fn show_export(&mut self, value: &str, interrupted: &AtomicBool) -> io::Result<bool> {
        execute!(
            io::stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        )?;
        self.alternate = false;
        {
            let mut out = io::stdout().lock();
            write!(
                out,
                "\r\n{value}\r\n\r\n选取后按 Enter 或 Esc 返回，Ctrl+C 退出。\r\n"
            )?;
            out.flush()?;
        }
        while !interrupted.load(Ordering::Relaxed) {
            if event::poll(Duration::from_millis(100))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                match key.code {
                    KeyCode::Enter | KeyCode::Esc => return Ok(true),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(false);
                    }
                    _ => {}
                }
            }
        }
        Ok(false)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if self.alternate {
            let _ = execute!(
                io::stdout(),
                DisableBracketedPaste,
                LeaveAlternateScreen,
                Show
            );
        }
        let _ = disable_raw_mode();
    }
}

enum Action {
    Continue,
    Exit,
    Print(String),
    Copy(String),
}

pub fn run(osc52: bool) -> Result<(), Box<dyn Error>> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("交互模式需要终端。可用 redflag search <关键词> --json 获取结果".into());
    }
    let interrupted = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&interrupted);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    let mut app = App::new(SearchClient::local(), osc52)?;

    let mut session = TerminalSession::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    event_loop(&mut terminal, &mut session, &mut app, &interrupted)?;
    Ok(())
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    session: &mut TerminalSession,
    app: &mut App,
    interrupted: &AtomicBool,
) -> io::Result<()> {
    let mut dirty = true;
    while !interrupted.load(Ordering::Relaxed) {
        if app.receive() || dirty {
            terminal.draw(|frame| view::draw(frame, app))?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        dirty = true;
        let action = match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => handle_key(app, key),
            Event::Paste(value) => {
                if app.popup.is_none()
                    && let Some(input) = app.input()
                {
                    let value = citation::plain_text(&value).replace('\n', " ");
                    input.insert(&value);
                }
                Action::Continue
            }
            _ => Action::Continue,
        };
        match action {
            Action::Continue => {}
            Action::Exit => return Ok(()),
            Action::Print(value) => {
                if !session.show_export(&value, interrupted)? {
                    return Ok(());
                }
                session.show_tui()?;
                terminal.clear()?;
            }
            Action::Copy(value) => {
                if let Some(popup) = &mut app.popup {
                    popup.notice = Some(match write_clipboard(&value) {
                        Ok(()) => "已发送复制请求（待终端确认）",
                        Err(_) => "此终端未能发送复制请求",
                    });
                }
            }
        }
    }
    Ok(())
}

fn handle_key(app: &mut App, key: KeyEvent) -> Action {
    use KeyCode::*;

    if key.code == Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        return Action::Exit;
    }
    let press = key.kind == KeyEventKind::Press;
    if let Some(popup) = &mut app.popup {
        let page_step = popup.document.viewport.max(1) as isize;
        match key.code {
            Esc | Char('q') if press => app.popup = None,
            Tab | Right if press => popup.cycle(false),
            BackTab | Left if press => popup.cycle(true),
            Up => popup.document.scroll(-1),
            Down => popup.document.scroll(1),
            PageUp => popup.document.scroll(-page_step),
            PageDown => popup.document.scroll(page_step),
            Char('p') if press => {
                if let Some(value) = popup.value() {
                    return Action::Print(value.into());
                }
            }
            Char('c') if app.osc52 && press => {
                if let Some(value) = popup.value() {
                    return Action::Copy(value.into());
                }
            }
            _ => {}
        }
        return Action::Continue;
    }

    match key.code {
        Tab | BackTab if press => {
            let backward = key.code == BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
            app.focus = app.focus.cycle(backward);
            return Action::Continue;
        }
        Esc if press => {
            if app.focus == Focus::List {
                return Action::Exit;
            }
            app.focus = Focus::List;
            return Action::Continue;
        }
        Enter if press => {
            match app.focus {
                Focus::List if app.selected().is_some() => app.focus = Focus::Body,
                Focus::List | Focus::Body => {}
                _ => app.submit(),
            }
            return Action::Continue;
        }
        _ => {}
    }

    if let Some(input) = app.input() {
        match key.code {
            Char(ch)
                if !key.modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                ) && !ch.is_control() =>
            {
                input.insert(citation::plain_text(ch.encode_utf8(&mut [0; 4])).as_str());
            }
            Left => input.left(),
            Right => input.right(),
            Home => input.home(),
            End => input.end(),
            Backspace => input.backspace(),
            Delete => input.delete(),
            _ => {}
        }
        return Action::Continue;
    }

    if app.focus == Focus::Sort {
        match key.code {
            Left | Up => app.sort = app.sort.cycle(true),
            Right | Down | Char(' ') => app.sort = app.sort.cycle(false),
            _ => {}
        }
        return Action::Continue;
    }

    let page_step = match app.focus {
        Focus::Body => app.body.viewport.max(1).saturating_sub(1).max(1),
        _ => app.list_step,
    } as isize;
    let movement = match key.code {
        Up => -1,
        Down => 1,
        PageUp => -page_step,
        PageDown => page_step,
        _ => 0,
    };
    if movement != 0 {
        if app.focus == Focus::Body {
            app.body.scroll(movement);
        } else {
            app.move_selection(movement);
        }
    } else if press
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
    {
        match key.code {
            Char('/') => app.focus = Focus::Query,
            Char('q') => return Action::Exit,
            Char('[') => app.paginate(false),
            Char(']') => app.paginate(true),
            Char('o') => app.open_popup(true),
            Char('y') => app.open_popup(false),
            _ => {}
        }
    }
    Action::Continue
}

fn write_clipboard(value: &str) -> io::Result<()> {
    let encoded = STANDARD.encode(value);
    let mut out = io::stdout().lock();
    write!(out, "\x1b]52;c;{encoded}\x07")?;
    out.flush()
}
