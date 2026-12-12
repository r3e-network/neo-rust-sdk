mod integration;

#[test]
fn cli_version_matches_package() {
	let cli = integration::utils::CliTest::new();
	let output = cli.run(&["--version"]);
	integration::utils::assert_success(&output);
	assert_eq!(
		String::from_utf8(output.stdout).unwrap().trim(),
		format!("neo-cli {}", env!("CARGO_PKG_VERSION"))
	);
}
