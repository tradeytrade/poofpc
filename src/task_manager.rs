//! The task manager: what runs inside PoofPC, how much it uses, and a way to end it.

use crate::processes::{Kind, Process, Processes};
use crate::shell::size;
use crate::tasks::{Task, Tasks};
use crate::theme;
use eframe::egui::{self, Align, Layout, RichText, Ui, vec2};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(1);

/// The share of the whole processor, and the memory in bytes.
type Sample = HashMap<u32, (f32, u64)>;

pub struct TaskManager {
    sampler: Option<Task<Sample>>,
    /// The window was painted since the last sample. Nothing is measured for a hidden one.
    visible: Arc<AtomicBool>,
    latest: Sample,
}

impl TaskManager {
    pub fn new(processes: &Processes, tasks: &Tasks) -> Self {
        let visible = Arc::new(AtomicBool::new(true));
        let (list, seen) = (processes.clone(), visible.clone());
        let sampler = tasks.start(move |job, emit| {
            let mut before: HashMap<u32, (Duration, Instant)> = HashMap::new();
            let mut next = Instant::now();
            while !job.is_cancelled() {
                std::thread::sleep(Duration::from_millis(50));
                if Instant::now() < next || !seen.swap(false, Ordering::Relaxed) {
                    continue;
                }
                next = Instant::now() + INTERVAL;
                let running = list.lock().unwrap().clone();
                emit(measure(&running, &mut before));
            }
        });
        Self {
            sampler: sampler.ok(),
            visible,
            latest: Sample::new(),
        }
    }

    pub fn update(&mut self) {
        if let Some(sampler) = &self.sampler
            && let Some(latest) = sampler.poll().0.pop()
        {
            self.latest = latest;
        }
    }

    pub fn stop(&self) {
        if let Some(sampler) = &self.sampler {
            sampler.job.cancel();
        }
    }

    /// Returns the number of what the user wants to end.
    pub fn show(&mut self, ui: &mut Ui, running: &[Process]) -> Option<u32> {
        self.visible.store(true, Ordering::Relaxed);
        let mut end = None;
        egui::Panel::bottom(ui.scope_id().with("note"))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 6)))
            .show(ui, |ui| {
                ui.weak("Only what runs inside PoofPC. Windows are a part of poofpc itself.");
            });
        const COLUMNS: [(&str, f32); 5] = [
            ("Name", 84.0),
            ("Kind", 74.0),
            ("PID", 44.0),
            ("CPU", 52.0),
            ("Memory", 72.0),
        ];
        let cell = |ui: &mut Ui, i: usize, text: RichText| {
            let layout = if i < 2 {
                Layout::left_to_right(Align::Center)
            } else {
                Layout::right_to_left(Align::Center)
            };
            ui.allocate_ui_with_layout(vec2(COLUMNS[i].1, 24.0), layout, |ui| {
                ui.set_min_width(COLUMNS[i].1);
                ui.add(egui::Label::new(text).truncate());
            });
        };
        ui.horizontal(|ui| {
            for (i, (name, _)) in COLUMNS.iter().enumerate() {
                cell(ui, i, RichText::new(*name).size(12.0).color(theme::DIM));
            }
        });
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            26.0,
            running.len(),
            |ui, rows| {
                for process in &running[rows] {
                    ui.horizontal(|ui| {
                        ui.set_min_height(26.0);
                        let used = self.latest.get(&process.id);
                        let dash = "–".to_owned();
                        let texts = [
                            process.name.clone(),
                            process.kind.name().to_owned(),
                            process.id.to_string(),
                            used.map_or(dash.clone(), |u| format!("{:.1} %", u.0)),
                            used.map_or(dash, |u| size(u.1)),
                        ];
                        for (i, text) in texts.into_iter().enumerate() {
                            cell(ui, i, RichText::new(text));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if process.kind != Kind::System && ui.small_button("End task").clicked()
                            {
                                end = Some(process.id);
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let detail = RichText::new(&process.detail).weak();
                                ui.add(egui::Label::new(detail).truncate());
                            });
                        });
                    });
                }
            },
        );
        end
    }
}

/// `before` holds the processor time of the last measurement.
fn measure(running: &[Process], before: &mut HashMap<u32, (Duration, Instant)>) -> Sample {
    let cores = std::thread::available_parallelism().map_or(1, usize::from) as f32;
    let mut sample = Sample::new();
    for process in running {
        let Some(used) = process.usage() else {
            continue;
        };
        let now = Instant::now();
        let cpu = match before.insert(process.id, (used.cpu, now)) {
            // Fewer programs than before can have used less time together.
            Some((cpu, then)) => {
                used.cpu.saturating_sub(cpu).as_secs_f32() / (now - then).as_secs_f32().max(0.001)
            }
            None => 0.0,
        };
        sample.insert(process.id, ((cpu / cores * 100.0).min(100.0), used.memory));
    }
    before.retain(|id, _| sample.contains_key(id));
    sample
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Job;
    use crate::processes::SYSTEM_ID;

    #[test]
    fn only_things_with_programs_of_their_own_are_measured() {
        let job = Arc::new(Job::new().unwrap());
        let mut command = Process::new(1008, Kind::Command, "ping", "");
        command.job = Arc::downgrade(&job);
        let running = [
            Process::new(SYSTEM_ID, Kind::System, "poofpc", ""),
            Process::new(1000, Kind::App, "notepad", ""),
            Process::new(1004, Kind::Server, "server", ""),
            // A command that PoofPC runs itself, so no program belongs to it.
            command,
        ];
        let mut before = HashMap::new();
        measure(&running, &mut before);
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(100) {}
        let sample = measure(&running, &mut before);
        assert_eq!(sample.len(), 1);
        let (cpu, memory) = sample[&SYSTEM_ID];
        assert!(
            cpu > 0.0 && cpu <= 100.0 && memory > 100_000,
            "{cpu} {memory}"
        );
    }
}
