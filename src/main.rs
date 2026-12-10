mod agent;
mod tools;
mod zen;

use iced::widget::{button, column, container, pick_list, row, scrollable, text, text_input};
use iced::{Background, Border, Color, Element, Fill, Font, Task, Theme, color, theme::Palette};
use serde_json::{Value, json};
use std::path::PathBuf;

const BG: Color = color!(0x131313);
const SIDEBAR: Color = color!(0x0d0d0d);
const PANEL: Color = color!(0x1c1c1c);
const BORDER: Color = color!(0x2b2b2b);
const MILK: Color = color!(0xece8dc);
const MUTED: Color = color!(0x8b8880);
const GREEN: Color = color!(0x8fbf8f);
const RED: Color = color!(0xd98a8a);

fn main() -> iced::Result {
    iced::application(App::boot, App::update, App::view)
        .title("Dorean")
        .theme(|_: &App| {
            Theme::custom(
                "Dorean",
                Palette { background: BG, text: MILK, primary: MILK, success: GREEN, warning: color!(0xd9c58a), danger: RED },
            )
        })
        .antialiasing(true)
        .window_size((1100.0, 720.0))
        .run()
}

#[derive(Clone, Debug)]
enum Message {
    Models(Result<Vec<zen::Model>, String>),
    Pick(zen::Model),
    Input(String),
    Send,
    Stop,
    New,
    Agent(agent::Event),
}

struct App {
    cwd: PathBuf,
    models: Vec<zen::Model>,
    model: Option<zen::Model>,
    history: Vec<Value>, // single source of truth: the chat is rendered straight from it
    live: String,
    input: String,
    status: String,
    run: Option<iced::task::Handle>,
    turn_start: usize,
}

impl App {
    fn boot() -> (Self, Task<Message>) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
        let app = App {
            history: fresh_history(&cwd),
            cwd,
            models: vec![],
            model: None,
            live: String::new(),
            input: String::new(),
            status: "loading free models…".into(),
            run: None,
            turn_start: 0,
        };
        (app, Task::perform(zen::free_models(), Message::Models))
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Models(Ok(m)) => {
                self.status.clear();
                self.model = m.first().cloned();
                self.models = m;
            }
            Message::Models(Err(e)) => self.status = format!("could not load models: {e}"),
            Message::Pick(m) => self.model = Some(m),
            Message::Input(s) => self.input = s,
            Message::New => {
                self.stop();
                self.history = fresh_history(&self.cwd);
                self.status.clear();
            }
            Message::Stop => {
                self.stop();
                self.history.truncate(self.turn_start + 1);
            }
            Message::Send => {
                let Some(model) = self.model.clone().filter(|_| self.run.is_none() && !self.input.trim().is_empty())
                else {
                    return Task::none();
                };
                self.turn_start = self.history.len();
                self.history.push(json!({"role":"user","content":self.input.trim()}));
                self.input.clear();
                self.status.clear();
                let (task, handle) =
                    Task::run(agent::run(model, self.history.clone(), self.cwd.clone()), Message::Agent).abortable();
                self.run = Some(handle);
                return task;
            }
            Message::Agent(ev) => match ev {
                agent::Event::Delta(d) => self.live.push_str(&d),
                agent::Event::Msg(m) => {
                    self.live.clear();
                    self.history.push(m);
                }
                agent::Event::Done => self.run = None,
                agent::Event::Error(e) => {
                    self.stop();
                    // Drop the partial turn (keep the prompt) so the history stays valid for the API.
                    self.history.truncate(self.turn_start + 1);
                    self.status = e;
                }
            },
        }
        Task::none()
    }

    fn stop(&mut self) {
        if let Some(h) = self.run.take() {
            h.abort();
        }
        self.live.clear();
    }

    fn view(&self) -> Element<'_, Message> {
        let sidebar = container(
            column![
                text("Dorean").size(22).color(MILK),
                text(self.cwd.display().to_string()).size(12).color(MUTED),
                button(text("New session").size(14)).on_press(Message::New).style(pill(PANEL, MILK)).width(Fill),
            ]
            .spacing(12),
        )
        .padding(16)
        .width(240)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(SIDEBAR)),
            border: Border { color: BORDER, width: 1.0, ..Default::default() },
            ..Default::default()
        });

        let mut chat = column![].spacing(14).padding(24);
        let no_key = std::env::var_os("OPENCODE_API_KEY").is_none();
        if self.history.len() <= 1 {
            chat = chat.push(text("Ask anything about this project.").color(MUTED));
            if no_key {
                chat = chat.push(
                    text("Set OPENCODE_API_KEY (an OpenCode Zen key) in your environment to chat; free models cost nothing.")
                        .size(13)
                        .color(MUTED),
                );
            }
        }
        for m in self.history.iter().skip(1) {
            chat = chat.push(message_view(m));
        }
        if !self.live.is_empty() {
            chat = chat.push(text(&self.live).color(MILK));
        } else if self.run.is_some() {
            chat = chat.push(text("working…").size(13).color(MUTED));
        }

        let busy = self.run.is_some();
        let prompt = container(
            row![
                text_input("Ask Dorean…", &self.input).on_input(Message::Input).on_submit(Message::Send).padding(10),
                pick_list(self.models.as_slice(), self.model.as_ref(), Message::Pick).padding(10),
                if busy {
                    button(text("Stop")).on_press(Message::Stop).style(pill(RED, BG)).padding(10)
                } else {
                    button(text("Send")).on_press(Message::Send).style(pill(MILK, BG)).padding(10)
                },
            ]
            .spacing(8),
        )
        .padding(16);

        let main = column![
            scrollable(chat).anchor_bottom().height(Fill).width(Fill),
            text(&self.status).color(RED).size(13),
            prompt,
        ]
        .padding(iced::Padding::ZERO.bottom(0));

        row![sidebar, container(main).width(Fill).height(Fill)].into()
    }
}

fn fresh_history(cwd: &std::path::Path) -> Vec<Value> {
    vec![json!({"role":"system","content":format!(
        "You are Dorean, a coding agent inside a desktop editor. The project directory is {}. \
         Use the tools to read, edit and run things; prefer `edit` for small changes. Be concise.",
        cwd.display())})]
}

fn message_view(m: &Value) -> Element<'_, Message> {
    let content = m["content"].as_str().unwrap_or("");
    match m["role"].as_str() {
        Some("user") => container(text(content).color(MILK))
            .padding(12)
            .width(Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(PANEL)),
                border: Border { color: BORDER, width: 1.0, radius: 8.into() },
                ..Default::default()
            })
            .into(),
        Some("tool") => {
            let lines: Vec<&str> = content.lines().collect();
            let mut col = column![].spacing(1);
            for l in lines.iter().take(30) {
                let c = match l.chars().next() {
                    Some('+') => GREEN,
                    Some('-') => RED,
                    _ => MUTED,
                };
                col = col.push(text(*l).font(Font::MONOSPACE).size(13).color(c));
            }
            if lines.len() > 30 {
                col = col.push(text(format!("… {} more lines", lines.len() - 30)).size(12).color(MUTED));
            }
            container(col).padding([0, 12]).into()
        }
        _ => {
            let mut col = column![].spacing(6);
            if !content.is_empty() {
                col = col.push(text(content).color(MILK));
            }
            for c in m["tool_calls"].as_array().into_iter().flatten() {
                let args = c["function"]["arguments"].as_str().unwrap_or("").replace('\n', " ");
                let args: String = args.chars().take(100).collect();
                col = col.push(text(format!("▸ {} {args}", c["function"]["name"].as_str().unwrap_or(""))).size(13).color(MUTED));
            }
            col.into()
        }
    }
}

fn pill(bg: Color, fg: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(Background::Color(Color { a: if matches!(status, button::Status::Hovered) { 0.85 } else { 1.0 }, ..bg })),
        text_color: fg,
        border: Border { color: BORDER, width: 1.0, radius: 8.into() },
        ..Default::default()
    }
}
