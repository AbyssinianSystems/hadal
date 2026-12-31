// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A real iced window with iced's own event loop, and a pen that Windows takes for a real one. The left half of
//! the window is the reader's. There a pen reaches the reader and iced hears nothing, and on the right it is
//! the other way round.
//!
//! No test harness: a window has to be opened on the main thread.

fn main() {
    // What `cargo nextest` asks before it runs a test.
    if std::env::args().any(|a| a == "--list") {
        if !std::env::args().any(|a| a == "--ignored") {
            println!("a_pen_reaches_the_reader_beside_iced: test");
        }
    } else {
        #[cfg(windows)]
        on_windows::run();
    }
}

#[cfg(windows)]
mod on_windows {
    use iced::widget::{container, space};
    use iced::{Element, Length, Subscription, Task, window};
    use pen_input::inject::{Pen, Pose, Step};
    use pen_input::{End, Event, Region, Sample};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[derive(Clone, Debug)]
    enum Message {
        Frame,
        Ready(Arc<Mutex<Option<Pen>>>),
        /// What iced itself heard of a pointer.
        Heard(iced::Event),
        Played(Result<(), String>),
    }

    #[derive(Default)]
    struct Seen {
        pen: Vec<Event>,
        /// How many events each call of the sink had.
        calls: Vec<usize>,
        iced: Vec<iced::Event>,
        played: Option<Result<(), String>>,
    }

    type Shared = Arc<Mutex<Seen>>;

    struct App {
        seen: Shared,
        frames: u32,
    }

    const MOVES: i32 = 60;

    fn pose(at: [i32; 2], i: i32) -> Pose {
        Pose { at, pressure: (i * 1024 / MOVES) as u32, tilt: [45, 0], rotation: 90, eraser: false, raw: [0, 0] }
    }

    fn play(pen: &Pen) -> Result<(), String> {
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        let stroke = |x: i32, moves: i32, eraser: bool| {
            let pose = |i: i32| Pose { eraser, ..pose([x + i * 3, 100 + i], i * MOVES / moves) };
            pen.play(Step::Hover, pose(0))?;
            wait(20);
            pen.play(Step::Down, pose(0))?;
            for i in 1..=moves {
                wait(2);
                pen.play(Step::Move, pose(i))?;
            }
            wait(2);
            pen.play(Step::Up, pose(moves))?;
            wait(300);
            Ok::<(), String>(())
        };
        for raw in [[0, 2], [0, 4], [0, 6], [2, 2], [2, 4], [2, 6], [4, 4], [6, 6], [0, 1]] {
            println!("PLAY {raw:?}");
            let pose = Pose { raw, ..pose([60, 100], 30) };
            for step in [Step::Hover, Step::Hover, Step::Down, Step::Move, Step::Move, Step::Up] {
                if let Err(e) = pen.play(step, pose) {
                    println!("{e}");
                }
                wait(40);
            }
        }
        stroke(50, MOVES, false)?;
        stroke(50, 5, true)?;
        stroke(500, 5, false)
    }

    impl App {
        fn update(&mut self, m: Message) -> Task<Message> {
            match m {
                Message::Frame => {
                    self.frames += 1;
                    if self.frames != 5 {
                        return Task::none();
                    }
                    let seen = self.seen.clone();
                    window::latest().and_then(move |id| {
                        let seen = seen.clone();
                        window::run(id, move |w| {
                            let region = Arc::new(Region::default());
                            region.set(Some([0.0, 0.0, 400.0, 600.0]));
                            let sink = move |events: Vec<Event>| {
                                let mut seen = seen.lock().unwrap();
                                seen.calls.push(events.len());
                                seen.pen.extend(events);
                                drop(seen);
                                // A window that is busy for longer than the pen takes for its next places.
                                std::thread::sleep(Duration::from_millis(15));
                            };
                            pen_input::listen(w, region, sink).unwrap();
                            Message::Ready(Arc::new(Mutex::new(Some(Pen::over(w).unwrap()))))
                        })
                    })
                }
                Message::Ready(pen) => {
                    let pen = pen.lock().unwrap().take().unwrap();
                    let (tx, rx) = iced::futures::channel::oneshot::channel();
                    std::thread::spawn(move || tx.send(play(&pen)));
                    Task::perform(rx, |r| Message::Played(r.unwrap_or_else(|_| Err("the pen's thread died".into()))))
                }
                Message::Heard(e) => {
                    self.seen.lock().unwrap().iced.push(e);
                    Task::none()
                }
                Message::Played(r) => {
                    self.seen.lock().unwrap().played = Some(r);
                    iced::exit()
                }
            }
        }

        fn view(&self) -> Element<'_, Message> {
            container(space()).width(Length::Fill).height(Length::Fill).into()
        }

        fn subscription(&self) -> Subscription<Message> {
            let heard = iced::event::listen().filter_map(|e| {
                let pointer = matches!(
                    e,
                    iced::Event::Touch(_)
                        | iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_) | iced::mouse::Event::ButtonReleased(_))
                );
                pointer.then_some(Message::Heard(e))
            });
            Subscription::batch([window::frames().map(|_| Message::Frame), heard])
        }
    }

    pub fn run() {
        let seen = Shared::default();
        let given = seen.clone();
        let boot = move || (App { seen: given.clone(), frames: 0 }, Task::none());
        let window = window::Settings {
            size: iced::Size::new(800.0, 600.0),
            position: window::Position::Specific(iced::Point::new(50.0, 50.0)),
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        };
        // Nobody can close a window that hangs on a CI runner.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            eprintln!("the window is still open after a minute");
            std::process::exit(1);
        });
        iced::application(boot, App::update, App::view).subscription(App::subscription).window(window).run().unwrap();

        let seen = seen.lock().unwrap();
        println!("sink calls: {:?}\npen: {:#?}\niced: {:#?}", seen.calls, seen.pen, seen.iced);
        assert_eq!(seen.played, Some(Ok(())), "the pen could not be played");
        let strokes: Vec<&[Event]> = seen.pen.split_inclusive(|e| matches!(e, Event::Up(_) | Event::Lost)).collect();
        assert_eq!(strokes.len(), 2, "one for each stroke on the left");

        let [Event::Down(first), moves @ .., Event::Up(_)] = strokes[0] else { panic!("no whole stroke") };
        let near = |s: &Sample, [x, y]: [f64; 2]| (s.at[0] - x).abs() <= 1.5 && (s.at[1] - y).abs() <= 1.5;
        assert!(near(first, [50.0, 100.0]), "{first:?}");
        assert!((first.tilt - 0.5).abs() < 0.01 && first.tilt_direction == 0.0 && first.rotation == 0.25, "{first:?}");
        assert_eq!(first.end, End::Tip);
        let moves: Vec<Sample> = moves.iter().map(|e| if let Event::Move(s) = e { *s } else { panic!("{e:?}") }).collect();
        assert!(seen.calls.iter().any(|n| *n > 1), "the busy window got several places at once");
        for i in 1..=MOVES {
            let want = [f64::from(50 + i * 3), f64::from(100 + i)];
            let pressure = (i * 1024 / MOVES) as f32 / 1024.0;
            assert!(moves.iter().any(|s| near(s, want) && (s.pressure - pressure).abs() < 0.002), "place {i} is missing");
        }
        assert!(moves.windows(2).all(|m| m[0].time <= m[1].time && m[0].at[0] <= m[1].at[0]), "oldest first");
        assert!(strokes[1].iter().all(|e| !matches!(e, Event::Down(s) | Event::Move(s) if s.end != End::Eraser)));

        // Hovering is iced's, which moves its cursor with it. Contact is not.
        use iced::touch::Event::{FingerLifted, FingerPressed};
        let contact: Vec<f32> = seen
            .iced
            .iter()
            .filter_map(|e| match e {
                iced::Event::Touch(FingerPressed { position, .. } | FingerLifted { position, .. }) => Some(position.x),
                iced::Event::Mouse(_) => Some(-1.0),
                _ => None,
            })
            .collect();
        assert!(contact.len() == 2 && contact.iter().all(|x| *x > 400.0), "only the stroke on the right: {contact:?}");
        println!("test a_pen_reaches_the_reader_beside_iced ... ok");
    }
}
