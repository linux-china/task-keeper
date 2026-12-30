use std::collections::HashMap;
use std::env;
use std::fs::File;
use std::io::BufReader;
use crate::polyglot::PATH_SEPARATOR;
use colored::Colorize;


pub fn is_available() -> bool {
    env::current_dir()
        .map(|dir| dir.join(".sdkmanrc").exists())
        .unwrap_or(false)
}

/// Candidates and their versions in `.sdkmanrc`
pub fn read_sdkmanrc() -> anyhow::Result<HashMap<String, String>> {
    let sdkmanrc_file = File::open(".sdkmanrc")?;
    Ok(java_properties::read(BufReader::new(sdkmanrc_file))?)
}

pub fn init_env() {
    let sdkman_map = match read_sdkmanrc() {
        Ok(sdkman_map) => sdkman_map,
        Err(e) => {
            // tasks run with the default versions
            eprintln!("{} .sdkmanrc is ignored: {:#}", "[tk] Warning:".bold().yellow(), e);
            return;
        }
    };
    let candidates_home = dirs::home_dir().unwrap().join(".sdkman").join("candidates");
    //iterate over the sdkman_map
    for (key, value) in sdkman_map.iter() {
        let candidate_home_name = format!("{}_HOME", key.to_uppercase());
        let candidate_home_path = candidates_home.join(key).join(value);
        // without version, the path is the directory of all versions
        if !value.is_empty() && candidate_home_path.exists() {
            // set candidate home env variable
            unsafe {
                env::set_var(&candidate_home_name, &candidate_home_path.to_string_lossy().to_string());
            }
            // Add candidate bin path to PATH env variable on first position
            let candidate_bin_path = candidates_home.join(key).join(value).join("bin");
            let bin_path = if candidate_bin_path.exists() {
                candidate_bin_path.to_string_lossy().to_string()
            } else {
                candidate_home_path.to_string_lossy().to_string()
            };
            if let Ok(path) = env::var("PATH") {
                unsafe {
                    env::set_var("PATH", format!("{}{}{}", bin_path, PATH_SEPARATOR, path));
                }
            }
        }
    }
}

pub fn diagnose() -> usize {
    let sdkman_map = match read_sdkmanrc() {
        Ok(sdkman_map) => sdkman_map,
        Err(e) => {
            println!("{} failed to read .sdkmanrc: {:#}", "Warning:".bold().yellow(), e);
            return 1;
        }
    };
    let candidates_home = dirs::home_dir().unwrap().join(".sdkman").join("candidates");
    let mut problems_count = 0;
    for (key, value) in sdkman_map.iter() {
        let candidate_home_path = candidates_home.join(key).join(value);
        if !candidate_home_path.exists() {
            problems_count += 1;
            println!("{} {} found in .sdkmanrc, but not installed, please use `sdk install {} {}` to install it.",
                     "Warning:".bold().yellow(),
                     key, key, value);
        }
    }
    problems_count
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn test_init_env() {
        init_env();
        println!("JAVA_HOME: {}", env::var("JAVA_HOME").expect("env: JAVA_HOME"));
        println!("JBANG_HOME: {}", env::var("JBANG_HOME").expect("env: JBANG_HOME"));
        println!("PATH: {}", env::var("PATH").expect("env: PATH"));
    }
}
