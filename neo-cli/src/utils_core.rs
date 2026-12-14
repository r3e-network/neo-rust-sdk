// Core utilities for CLI operations
use colored::*;
use comfy_table::{Attribute, Cell, Color, ContentArrangement, Table, presets::UTF8_FULL};
use dialoguer::{Confirm, Input, Password, Select, theme::ColorfulTheme};
use std::{
	io::{self, Write},
	sync::atomic::{AtomicBool, Ordering},
	thread,
	time::Duration,
};

/// Print an informational message with icon
pub fn print_info(message: &str) {
	println!("{} {}", "ℹ".bright_blue(), message);
}

/// Print a success message with icon
pub fn print_success(message: &str) {
	println!("{} {}", "✅".bright_green(), message.bright_green());
}

/// Print an error message with icon
pub fn print_error(message: &str) {
	eprintln!("{} {}", "❌".bright_red(), message.bright_red());
}

/// Print a warning message with icon
pub fn print_warning(message: &str) {
	println!("{} {}", "⚠️".bright_yellow(), message.bright_yellow());
}

/// Create a beautiful table for displaying data
pub fn create_table() -> Table {
	let mut table = Table::new();
	table
		.load_preset(UTF8_FULL)
		.set_content_arrangement(ContentArrangement::Dynamic)
		.set_header(vec![
			Cell::new("Field").add_attribute(Attribute::Bold).fg(Color::Cyan),
			Cell::new("Value").add_attribute(Attribute::Bold).fg(Color::Cyan),
		]);
	table
}

/// Append a formatted cyan-label / colored-value row to a two-column table.
pub fn add_kv_row(table: &mut Table, key: &str, value: impl std::fmt::Display, color: Color) {
	table.add_row(vec![Cell::new(key).fg(Color::Cyan), Cell::new(value.to_string()).fg(color)]);
}

/// Create an indeterminate spinner
pub fn create_spinner(message: &str) -> LightweightProgress {
	let mut pb = LightweightProgress::new(0, message);
	pb.enable_spinner();
	pb
}

/// Prompt user for yes/no confirmation with custom message
pub fn prompt_yes_no(message: &str) -> Result<bool, io::Error> {
	Confirm::with_theme(&ColorfulTheme::default())
		.with_prompt(message)
		.default(false)
		.interact()
		.map_err(|e| io::Error::other(e))
}

/// Prompt user for password input
pub fn prompt_password(message: &str) -> Result<String, io::Error> {
	Password::with_theme(&ColorfulTheme::default())
		.with_prompt(message)
		.interact()
		.map_err(|e| io::Error::other(e))
}

/// Prompt user for text input
pub fn prompt_input(message: &str) -> Result<String, io::Error> {
	Input::with_theme(&ColorfulTheme::default())
		.with_prompt(message)
		.interact_text()
		.map_err(|e| io::Error::other(e))
}

/// Prompt user to select from a list of options
pub fn prompt_select(message: &str, options: &[&str]) -> Result<usize, io::Error> {
	Select::with_theme(&ColorfulTheme::default())
		.with_prompt(message)
		.items(options)
		.default(0)
		.interact()
		.map_err(|e| io::Error::other(e))
}

/// Minimal progress indicator to avoid heavy dependencies.
pub struct LightweightProgress {
	len: u64,
	pos: u64,
	message: String,
	spinner: bool,
	stop_flag: Option<std::sync::Arc<AtomicBool>>,
	worker: Option<thread::JoinHandle<()>>,
}

impl LightweightProgress {
	pub fn new(len: u64, message: &str) -> Self {
		Self {
			len,
			pos: 0,
			message: message.to_string(),
			spinner: false,
			stop_flag: None,
			worker: None,
		}
	}

	pub fn enable_spinner(&mut self) {
		if self.spinner {
			return;
		}
		self.spinner = true;
		let message = self.message.clone();
		let stop = std::sync::Arc::new(AtomicBool::new(false));
		let stop_handle = stop.clone();
		self.stop_flag = Some(stop);
		self.worker = Some(thread::spawn(move || {
			let frames = ['⠁', '⠂', '⠄', '⡀', '⢀', '⠠', '⠐', '⠈'];
			let mut idx = 0;
			while !stop_handle.load(Ordering::Relaxed) {
				print!("\r{} {}", frames[idx], message);
				let _ = io::stdout().flush();
				idx = (idx + 1) % frames.len();
				thread::sleep(Duration::from_millis(120));
			}
		}));
	}

	pub fn finish_with_message(&mut self, msg: &str) {
		self.message = msg.to_string();
		self.pos = self.len;
		self.stop_spinner();
		if self.spinner {
			print!("\r✔ {}", self.message);
		} else {
			self.render();
		}
		println!();
	}

	fn stop_spinner(&mut self) {
		if let Some(flag) = self.stop_flag.take() {
			flag.store(true, Ordering::Relaxed);
		}
		if let Some(handle) = self.worker.take() {
			let _ = handle.join();
		}
	}

	fn render(&mut self) {
		if self.len > 0 {
			print!("\r[{}/{}] {}", self.pos, self.len, self.message);
		} else {
			print!("\r{}", self.message);
		}
		let _ = io::stdout().flush();
	}
}

impl Drop for LightweightProgress {
	fn drop(&mut self) {
		self.stop_spinner();
	}
}

/// Display a formatted key-value pair
pub fn display_key_value(key: &str, value: &str) {
	println!("{}: {}", key.bright_cyan().bold(), value.bright_white());
}

/// Print a section header
pub fn print_section_header(title: &str) {
	println!();
	println!("{}", title.bright_green().bold().underline());
	println!("{}", "─".repeat(title.len()).bright_green());
}

/// Display a loading animation for async operations
pub async fn with_loading<F, T>(message: &str, future: F) -> T
where
	F: std::future::Future<Output = T>,
{
	let mut spinner = create_spinner(message);
	let result = future.await;
	spinner.finish_with_message(&format!("{} ✅", message));
	result
}

/// Create a status indicator
pub fn status_indicator(status: &str) -> ColoredString {
	match status.to_lowercase().as_str() {
		"success" | "ok" | "active" | "online" => "●".bright_green(),
		"warning" | "pending" | "syncing" => "●".bright_yellow(),
		"error" | "failed" | "offline" => "●".bright_red(),
		"info" | "unknown" => "●".bright_blue(),
		_ => "●".bright_white(),
	}
}
