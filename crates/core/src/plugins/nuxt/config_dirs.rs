//! The directories that the paths in one Nuxt config resolve against.

use std::path::{Component, Path, PathBuf};

use fallow_graph::resolve::ScopedPathAlias;

use super::{
    NuxtPlugin, Plugin, PluginResult, config_parser, default_nuxt_src_dir, extract_nuxt_src_dir,
    layers,
};

/// The root directory and the source directory of one Nuxt app or layer,
/// relative to the project root.
pub(super) struct AppDirs {
    pub app_dir: PathBuf,
    pub src_dir: PathBuf,
}

/// The app that uses a layer.
pub(super) struct LayerHost {
    pub dirs: AppDirs,
    /// `experimental.localLayerAliases` of the app, which is on by default.
    pub local_layer_aliases: bool,
}

/// The app that a config belongs to.
///
/// A run for the project root also reads the configs below it: a workspace
/// app, a playground, or a layer. The paths of an app config resolve against
/// that app. Nuxt merges the config of a layer into the app that uses it, and
/// resolves each directory alias in the merged config against that app.
pub(super) struct ConfigDirs<'a> {
    config_path: &'a Path,
    root: &'a Path,
    pub own: AppDirs,
    /// The configured `srcDir`, when it is not the default source directory.
    pub custom_src_dir: Option<PathBuf>,
    /// The configured `srcDir`, also when it is the default source directory.
    configured_src_dir: Option<PathBuf>,
    /// The app that uses this config as a layer.
    host: Option<LayerHost>,
    /// Whether only the rewritten form of an app config uses this config as a
    /// layer. Its files then take no aliases of an independent app.
    is_rewritten_layer: bool,
}

impl<'a> ConfigDirs<'a> {
    pub fn read(ast: &config_parser::ParsedConfigAst<'a, '_>, root: &'a Path) -> Self {
        let config_path = ast.path;
        let config_dir = config_path.parent().unwrap_or(root);
        let app_dir = config_dir
            .strip_prefix(root)
            .unwrap_or_else(|_| Path::new(""))
            .to_path_buf();
        let default_src_dir = app_dir.join(default_nuxt_src_dir(&root.join(&app_dir)));
        let configured_src_dir = extract_nuxt_src_dir(ast, root);
        let custom_src_dir = configured_src_dir
            .clone()
            .filter(|dir| *dir != default_src_dir);
        let host = (!app_dir.as_os_str().is_empty())
            .then(|| layers::layer_host(root, config_dir))
            .flatten();
        let is_rewritten_layer = host.is_none()
            && !app_dir.as_os_str().is_empty()
            && config_parser::read_either(|| layers::layer_host(root, config_dir)).is_some();
        Self {
            config_path,
            root,
            own: AppDirs {
                src_dir: custom_src_dir.clone().unwrap_or(default_src_dir),
                app_dir,
            },
            custom_src_dir,
            configured_src_dir,
            host,
            is_rewritten_layer,
        }
    }

    pub fn is_layer(&self) -> bool {
        self.host.is_some()
    }

    /// Whether the config belongs to an app below the project root that no
    /// other app uses as a layer.
    fn is_nested_app(&self) -> bool {
        !self.own.app_dir.as_os_str().is_empty() && !self.is_layer()
    }

    /// The source directory whose convention files need entry patterns of their
    /// own. The static patterns cover the default source directory of the
    /// project root only.
    pub fn src_dir_with_entries(&self) -> Option<&Path> {
        if self.is_nested_app() {
            self.configured_src_dir.as_deref()
        } else {
            self.custom_src_dir.as_deref()
        }
    }

    /// The project-relative path that a config value names.
    pub fn path(&self, raw: &str) -> Option<String> {
        let base = self.host.as_ref().map_or(&self.own, |host| &host.dirs);
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("@/")) {
            Some(join_config_path(&base.src_dir, rest))
        } else if let Some(rest) = raw.strip_prefix("~~/").or_else(|| raw.strip_prefix("@@/")) {
            Some(join_config_path(&base.app_dir, rest))
        } else {
            config_parser::normalize_config_path(raw, self.config_path, self.root)
        }
    }

    /// Add the directory aliases of the app or of the layer.
    ///
    /// Nuxt resolves the aliases in the source files of a layer against that
    /// layer, unless the app turns `experimental.localLayerAliases` off. The
    /// aliases of the app apply to the other files of the layer.
    pub fn add_directory_aliases(&self, result: &mut PluginResult) {
        let AppDirs { app_dir, src_dir } = &self.own;
        if let Some(host) = &self.host {
            if host.local_layer_aliases {
                let mut aliases = Vec::new();
                push_aliases(&mut aliases, &["~/", "@/"], src_dir);
                push_aliases(&mut aliases, &["~~/", "@@/"], app_dir);
                scope_aliases(result, src_dir, &aliases);
            }
        } else if self.is_rewritten_layer {
            // The rewritten form adds the aliases of the layer.
        } else if self.is_nested_app() {
            push_aliases(&mut result.path_aliases, &["~/", "@/"], src_dir);
            push_aliases(&mut result.path_aliases, &["~~/", "@@/"], app_dir);
            for (prefix, target) in NuxtPlugin.path_aliases(&self.root.join(app_dir)) {
                if prefix.starts_with('#') {
                    push_aliases(&mut result.path_aliases, &[prefix], &app_dir.join(target));
                }
            }
        } else if let Some(src_dir) = &self.custom_src_dir {
            push_aliases(&mut result.path_aliases, &["~/", "@/"], src_dir);
        }
    }

    /// Limit the aliases of an app below the project root to the files of that
    /// app, so `~/` keeps its meaning in the other apps. The source directory
    /// can be outside the directory of the config file.
    pub fn scope_app_aliases(&self, result: &mut PluginResult) {
        if !self.is_nested_app() || self.is_rewritten_layer {
            return;
        }
        let AppDirs { app_dir, src_dir } = &self.own;
        let aliases = std::mem::take(&mut result.path_aliases);
        scope_aliases(result, app_dir, &aliases);
        if !src_dir.starts_with(app_dir) {
            scope_aliases(result, src_dir, &aliases);
        }
    }
}

fn push_aliases(aliases: &mut Vec<(String, String)>, prefixes: &[&str], dir: &Path) {
    let dir = config_parser::path_to_config_string(dir);
    aliases.extend(
        prefixes
            .iter()
            .map(|prefix| ((*prefix).to_string(), dir.clone())),
    );
}

/// Add `aliases` for the files below `scope`. The project root is not a scope,
/// because it contains the files of every other app.
fn scope_aliases(result: &mut PluginResult, scope: &Path, aliases: &[(String, String)]) {
    if scope.as_os_str().is_empty() {
        return;
    }
    let scope = config_parser::path_to_config_string(scope);
    result
        .scoped_path_aliases
        .extend(aliases.iter().map(|(prefix, replacement)| ScopedPathAlias {
            scope: scope.clone(),
            prefix: prefix.clone(),
            replacement: replacement.clone(),
            fallback_scope: None,
        }));
}

/// Join two project-relative paths. A path that leaves the project root keeps
/// its leading `..`, so it does not name a file inside the root.
pub(super) fn join_config_path(base: &Path, path: &str) -> String {
    let path = config_parser::path_from_config_string(path);
    if base.as_os_str().is_empty() {
        return config_parser::path_to_config_string(&path);
    }
    let mut joined = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(joined.components().next_back(), Some(Component::Normal(_))) =>
            {
                joined.pop();
            }
            component => joined.push(component),
        }
    }
    config_parser::path_to_config_string(&joined)
}
