#[cfg(test)]
mod tests {
	use crate::integration::utils::{CliTest, assert_output_contains, assert_success};

	#[test]
	fn every_listed_template_generates_without_a_network_profile() {
		let cli = CliTest::new();
		let invalid = cli.create_temp_file("malformed JSON");
		let profile = invalid.to_str().unwrap();
		let listed = cli.run(&["--config", profile, "generate", "--list"]);
		assert_success(&listed);
		let dir = cli.temp_dir.path().join("with spaces");
		let parent = dir.to_str().unwrap();
		for id in ["basic-dapp", "nep17-token", "nft", "defi", "oracle"] {
			assert_output_contains(&listed, id);
			let args = ["--config", profile, "generate", "--dir", parent, "--template", id, id];
			assert_success(&cli.run(&args));
			let root = dir.join(id);
			let cargo = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
			let manifest: toml::Value = toml::from_str(&cargo).unwrap();
			assert_eq!(manifest["package"]["name"].as_str(), Some(id));
			assert_eq!(manifest["dependencies"]["neo3"].as_str(), Some(neo3::VERSION));
			for path in ["README.md", "src/main.rs", "Cargo.toml"] {
				let data = std::fs::read_to_string(root.join(path)).unwrap();
				assert!(!data.contains("{{project_name}}") && !data.contains("{{neo3_version}}"));
			}
			let main = root.join("src/main.rs");
			std::fs::write(&main, "// user changes").unwrap();
			assert!(!cli.run(&args).status.success());
			assert_eq!(std::fs::read_to_string(main).unwrap(), "// user changes");
		}
		assert_eq!(std::fs::read_to_string(invalid).unwrap(), "malformed JSON");
	}

	#[test]
	fn invalid_project_names_do_not_create_partial_projects() {
		let cli = CliTest::new();
		let root = cli.temp_dir.path().join("projects");
		for name in ["bad name", "invalid.name", "nested/project", "123project", "_"] {
			let result = cli.run(&["generate", "--dir", root.to_str().unwrap(), name]);
			assert!(!result.status.success(), "{name}");
		}
		assert!(!root.exists());
	}

	#[test]
	fn test_generate_list_templates() {
		let cli = CliTest::new();

		let output = cli.run_command(&["generate", "--list"]);

		assert_success(&output);
		assert_output_contains(&output, "Available Project Templates");
		assert_output_contains(&output, "Basic Neo dApp");
		assert_output_contains(&output, "NEP-17 Token");
	}
}
