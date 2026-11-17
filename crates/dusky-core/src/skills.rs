use crate::error::{OrchestratorError, Result};
use crate::provider::ProviderKind;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedSkill {
    pub id: &'static str,
    pub rel_path: &'static str,
    pub content: &'static str,
}

pub const EMBEDDED_SKILLS: &[EmbeddedSkill] = &[
    EmbeddedSkill {
        id: "flow/references/task-state",
        rel_path: "flow/references/task-state.md",
        content: include_str!("../../../assets/pipeline/skills/flow/references/task-state.md"),
    },
    EmbeddedSkill {
        id: "task",
        rel_path: "task/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/task/SKILL.md"),
    },
    EmbeddedSkill {
        id: "flow",
        rel_path: "flow/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/flow/SKILL.md"),
    },
    EmbeddedSkill {
        id: "requirement",
        rel_path: "requirement/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/requirement/SKILL.md"),
    },
    EmbeddedSkill {
        id: "design-doc",
        rel_path: "design-doc/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/design-doc/SKILL.md"),
    },
    EmbeddedSkill {
        id: "implement",
        rel_path: "implement/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/implement/SKILL.md"),
    },
    EmbeddedSkill {
        id: "verify",
        rel_path: "verify/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/verify/SKILL.md"),
    },
    EmbeddedSkill {
        id: "code-review",
        rel_path: "code-review/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/code-review/SKILL.md"),
    },
    EmbeddedSkill {
        id: "hotfix",
        rel_path: "hotfix/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/hotfix/SKILL.md"),
    },
    EmbeddedSkill {
        id: "git-commit",
        rel_path: "git-commit/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/git-commit/SKILL.md"),
    },
    EmbeddedSkill {
        id: "lang-rust",
        rel_path: "lang-rust/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/lang-rust/SKILL.md"),
    },
    EmbeddedSkill {
        id: "module-review",
        rel_path: "module-review/SKILL.md",
        content: include_str!("../../../assets/pipeline/skills/module-review/SKILL.md"),
    },
    EmbeddedSkill {
        id: "module-review/references/ReviewJava",
        rel_path: "module-review/references/ReviewJava.md",
        content: include_str!(
            "../../../assets/pipeline/skills/module-review/references/ReviewJava.md"
        ),
    },
    EmbeddedSkill {
        id: "module-review/references/ReviewRust",
        rel_path: "module-review/references/ReviewRust.md",
        content: include_str!(
            "../../../assets/pipeline/skills/module-review/references/ReviewRust.md"
        ),
    },
    EmbeddedSkill {
        id: "module-review/references/ReviewTs",
        rel_path: "module-review/references/ReviewTs.md",
        content: include_str!(
            "../../../assets/pipeline/skills/module-review/references/ReviewTs.md"
        ),
    },
];

pub const MANIFEST_JSON: &str = include_str!("../../../assets/pipeline/manifest.json");

/// Automated sanitisation scan verifying zero credentials, API tokens, or author-home absolute paths.
pub fn scan_sensitive_content(text: &str) -> std::result::Result<(), &'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("/users/") || lower.contains("c:\\users\\") {
        return Err("contains absolute user home path");
    }
    if lower.contains("bearer ey") || lower.contains("api_key") || lower.contains("apikey=") {
        return Err("contains API credential or bearer token");
    }
    if lower.contains("-----begin private key-----")
        || lower.contains("-----begin rsa private key-----")
    {
        return Err("contains private key");
    }
    Ok(())
}

pub struct SkillProvisioner;

impl SkillProvisioner {
    /// Preference order: canonical `~/.agents`, then provider-specific symlink trees.
    fn global_skill_candidates(home: &Path, skill_id: &str) -> Vec<PathBuf> {
        vec![
            home.join(".agents")
                .join("skills")
                .join(skill_id)
                .join("SKILL.md"),
            home.join(".gemini")
                .join("config")
                .join("skills")
                .join(skill_id)
                .join("SKILL.md"),
            home.join(".claude")
                .join("skills")
                .join(skill_id)
                .join("SKILL.md"),
            home.join(".claude")
                .join("commands")
                .join(format!("{skill_id}.md")),
        ]
    }

    /// Resolves global skill path if present and structurally readable.
    pub fn resolve_global_skill_path(
        home: &Path,
        provider: ProviderKind,
        skill_id: &str,
    ) -> Option<PathBuf> {
        let candidates: Vec<PathBuf> = match provider {
            ProviderKind::Claude | ProviderKind::Gemini => {
                Self::global_skill_candidates(home, skill_id)
            }
            _ => Self::global_skill_candidates(home, skill_id),
        };

        candidates.into_iter().find(|candidate| candidate.is_file())
    }

    /// Resolves project-local directory where skills should be provisioned for this provider.
    pub fn resolve_local_skill_dir(repo_root: &Path, provider: ProviderKind) -> PathBuf {
        match provider {
            ProviderKind::Claude => repo_root.join(".claude").join("skills"),
            _ => repo_root.join(".agents").join("skills"),
        }
    }

    /// Provisions missing pipeline skills into the repository working directory if not available globally.
    /// Returns the list of newly provisioned skill IDs.
    pub fn provision_missing_skills(
        repo_root: &Path,
        home: Option<&Path>,
        provider: ProviderKind,
    ) -> Result<Vec<String>> {
        let local_base = Self::resolve_local_skill_dir(repo_root, provider);
        let mut provisioned = Vec::new();

        for skill in EMBEDDED_SKILLS {
            // Verify path does not escape root (path traversal protection)
            if skill.rel_path.contains("..")
                || skill.rel_path.starts_with('/')
                || skill.rel_path.starts_with('\\')
            {
                return Err(OrchestratorError::TaskInputInvalid {
                    path: PathBuf::from(skill.rel_path),
                    reason: "illegal path traversal in embedded skill".to_string(),
                });
            }

            // 1. Check if global equivalent exists (if home is provided)
            if let Some(h) = home {
                // If it's a top-level skill (has SKILL.md), check global lookup
                let skill_id = skill.id.split('/').next().unwrap_or(skill.id);
                if Self::resolve_global_skill_path(h, provider, skill_id).is_some() {
                    continue;
                }
            }

            // 2. Check if local file already exists in project (preserve user customizations)
            let dest_path = local_base.join(skill.rel_path);
            if dest_path.exists() {
                continue;
            }

            // 3. Atomically write missing skill
            if let Some(parent) = dest_path.parent() {
                fs::create_dir_all(parent).map_err(|e| OrchestratorError::Io {
                    context: format!("creating skill directory {}", parent.display()),
                    source: e,
                })?;
            }

            let pid = std::process::id();
            let tmp_path = dest_path.with_extension(format!("tmp.{}", pid));
            fs::write(&tmp_path, skill.content).map_err(|e| OrchestratorError::Io {
                context: format!("writing temporary skill file {}", tmp_path.display()),
                source: e,
            })?;

            if let Err(e) = fs::rename(&tmp_path, &dest_path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(OrchestratorError::Io {
                    context: format!("renaming skill file to {}", dest_path.display()),
                    source: e,
                });
            }

            provisioned.push(skill.id.to_string());
        }

        Ok(provisioned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_embedded_skills_sanitisation_and_completeness() {
        assert_eq!(EMBEDDED_SKILLS.len(), 15);
        for skill in EMBEDDED_SKILLS {
            assert!(
                scan_sensitive_content(skill.content).is_ok(),
                "Skill {} failed sanitisation scan",
                skill.id
            );
            assert!(
                !skill.content.is_empty(),
                "Skill {} has empty content",
                skill.id
            );
        }
    }

    #[test]
    fn test_sanitisation_scanner_detects_violations() {
        assert!(scan_sensitive_content("clean skill content").is_ok());
        assert_eq!(
            scan_sensitive_content("path /Users/alice/repo").unwrap_err(),
            "contains absolute user home path"
        );
        assert_eq!(
            scan_sensitive_content("path C:\\Users\\bob\\repo").unwrap_err(),
            "contains absolute user home path"
        );
        assert_eq!(
            scan_sensitive_content("export API_KEY=secret").unwrap_err(),
            "contains API credential or bearer token"
        );
        assert_eq!(
            scan_sensitive_content("-----BEGIN RSA PRIVATE KEY-----").unwrap_err(),
            "contains private key"
        );
    }

    #[test]
    fn test_provisioning_skips_when_global_exists() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();

        // Create global skill for Gemini
        let global_gemini = home
            .join(".gemini")
            .join("config")
            .join("skills")
            .join("task");
        fs::create_dir_all(&global_gemini).unwrap();
        fs::write(global_gemini.join("SKILL.md"), "# Global Task").unwrap();

        let resolved =
            SkillProvisioner::resolve_global_skill_path(&home, ProviderKind::Gemini, "task");
        assert!(resolved.is_some());
        assert_eq!(resolved.unwrap(), global_gemini.join("SKILL.md"));
    }

    #[test]
    fn test_provisioning_writes_to_local_when_global_missing() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("empty_home");
        let repo = temp.path().join("repo");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&repo).unwrap();

        let provisioned =
            SkillProvisioner::provision_missing_skills(&repo, Some(&home), ProviderKind::Gemini)
                .unwrap();
        assert!(!provisioned.is_empty());

        let target_task = repo.join(".agents/skills/task/SKILL.md");
        assert!(target_task.is_file());
        let content = fs::read_to_string(target_task).unwrap();
        assert!(content.contains("Task Capture (/task)"));

        // Second run is idempotent and provisions nothing
        let second_run =
            SkillProvisioner::provision_missing_skills(&repo, Some(&home), ProviderKind::Gemini)
                .unwrap();
        assert!(second_run.is_empty());
    }

    #[test]
    fn test_provisioning_preserves_existing_user_skills() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let local_task = repo.join(".agents/skills/task/SKILL.md");
        fs::create_dir_all(local_task.parent().unwrap()).unwrap();
        fs::write(&local_task, "# Custom User Task Skill").unwrap();

        let provisioned =
            SkillProvisioner::provision_missing_skills(&repo, None, ProviderKind::Gemini).unwrap();
        // task was preserved
        assert!(!provisioned.contains(&"task".to_string()));
        let content = fs::read_to_string(&local_task).unwrap();
        assert_eq!(content, "# Custom User Task Skill");
    }

    #[test]
    fn test_claude_provisions_into_claude_skills() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();

        let provisioned =
            SkillProvisioner::provision_missing_skills(&repo, None, ProviderKind::Claude).unwrap();
        assert!(!provisioned.is_empty());

        assert!(repo.join(".claude/skills/task/SKILL.md").is_file());
        assert!(!repo.join(".agents/skills/task/SKILL.md").exists());
    }
}
