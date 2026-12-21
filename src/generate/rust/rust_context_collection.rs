use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use itertools::Itertools;
use log::{info, trace};
use walkdir::WalkDir;

use crate::generate::{
    cs_context_collection::TypeContextCollection,
    cs_type::CsType,
    cs_type_tag::CsTypeTag,
    metadata::CordlMetadata,
    rust::{
        rust_members::RustFeature,
        rust_type::{CustomArc, RustTypeRequirement},
    },
};

use super::{
    config::RustGenerationConfig, rust_context::RustContext, rust_name_resolver::RustNameResolver,
    rust_type::RustType,
};

#[derive(Default)]
pub struct RustContextCollection {
    // Should always be a TypeDefinitionIndex
    all_contexts: HashMap<CsTypeTag, RustContext>,
    pub alias_context: HashMap<CsTypeTag, CsTypeTag>,
    filled_types: HashSet<CsTypeTag>,
    filling_types: HashSet<CsTypeTag>,
    borrowing_types: HashSet<CsTypeTag>,
}

impl RustContextCollection {
    pub fn from_cs_collection(
        collection: TypeContextCollection,
        metadata: &CordlMetadata,
        config: &RustGenerationConfig,
    ) -> RustContextCollection {
        let mut rs_collection = RustContextCollection::default();

        info!("Making RustContextCollection from TypeContextCollection");
        for (tag, context) in collection.get() {
            rs_collection
                .all_contexts
                .insert(*tag, RustContext::make(*tag, context, metadata, config));
        }
        rs_collection.alias_context = collection.alias_context;

        info!("Filling typedefs in RustContextCollection");
        for (_, context) in collection.all_contexts {
            for (tag, cs_type) in context.typedef_types {
                rs_collection.fill(tag, cs_type, metadata, config);
            }
        }

        rs_collection
    }

    fn do_fill_rust_type(
        &mut self,
        rs_type: &mut RustType,
        cs_type: CsType,
        metadata: &CordlMetadata,
        config: &RustGenerationConfig,
    ) {
        let tag = rs_type.self_tag;

        if self.filled_types.contains(&tag) {
            return;
        }
        if self.filling_types.contains(&tag) {
            panic!("Currently filling type {tag:?}, cannot fill")
        }

        // Move ownership to local
        self.filling_types.insert(tag);

        let name_resolver = RustNameResolver {
            cordl_metadata: metadata,
            collection: self,
            config,
        };

        rs_type.fill(cs_type, &name_resolver, config);

        self.filled_types.insert(tag);
        self.filling_types.remove(&tag.clone());
    }

    pub fn fill(
        &mut self,
        type_tag: CsTypeTag,
        cs_type: CsType,
        metadata: &CordlMetadata,
        config: &RustGenerationConfig,
    ) {
        let context_tag = self.get_context_root_tag(type_tag);

        if self.filled_types.contains(&type_tag) {
            return;
        }

        if self.borrowing_types.contains(&context_tag) {
            panic!("Borrowing context {context_tag:?}");
        }

        // Move ownership to local
        let rs_type_entry = self
            .all_contexts
            .get_mut(&context_tag)
            .expect("No rs context")
            .typedef_types
            .remove_entry(&type_tag);

        // In some occasions, the rsContext can be empty
        if let Some((_t, mut rs_type)) = rs_type_entry {
            self.do_fill_rust_type(&mut rs_type, cs_type, metadata, config);

            // Move ownership back up
            self.all_contexts
                .get_mut(&context_tag)
                .expect("No rs context")
                .insert_rust_type(rs_type);
        }
    }

    ///
    /// By default will only look for nested types of the context, ignoring other rsTypes
    ///
    pub fn get_rust_type(&self, ty: CsTypeTag) -> Option<&RustType> {
        let context_root_tag = self.get_context_root_tag(ty);

        self.get_context(context_root_tag)
            .and_then(|c| c.get_types().get(&ty))
    }

    ///
    /// By default will only look for nested types of the context, ignoring other rsTypes
    ///
    pub fn get_rs_type_mut(&mut self, ty: CsTypeTag) -> Option<&mut RustType> {
        let context_root_tag = self.get_context_root_tag(ty);

        self.get_context_mut(context_root_tag)
            .and_then(|c| c.get_types_mut().get_mut(&ty))
    }

    pub fn borrow_rs_type<F>(&mut self, ty: CsTypeTag, func: F)
    where
        F: Fn(&mut Self, RustType) -> RustType,
    {
        let context_ty = self.get_context_root_tag(ty);
        if self.borrowing_types.contains(&context_ty) {
            panic!("Already borrowing this context!");
        }

        let context = self.all_contexts.get_mut(&context_ty).unwrap();

        // TODO: Needed?
        // self.borrowing_types.insert(context_ty);

        // search in root
        // clone to avoid failing il2rs_name
        let Some(declaring_rs_type) = context.typedef_types.get(&ty).cloned() else {
            panic!("No type {context_ty:#?} found!")
        };
        let _old_tag = declaring_rs_type.self_tag;
        let new_rs_ty = func(self, declaring_rs_type);

        let context = self.all_contexts.get_mut(&context_ty).unwrap();

        context.insert_rust_type(new_rs_ty);

        self.borrowing_types.remove(&context_ty);
    }

    pub fn get_context(&self, type_tag: CsTypeTag) -> Option<&RustContext> {
        let context_tag = self.get_context_root_tag(type_tag);
        if self.borrowing_types.contains(&context_tag) {
            panic!("Borrowing this context! {context_tag:?}");
        }
        self.all_contexts.get(&context_tag)
    }
    pub fn get_context_mut(&mut self, type_tag: CsTypeTag) -> Option<&mut RustContext> {
        let context_tag = self.get_context_root_tag(type_tag);
        if self.borrowing_types.contains(&context_tag) {
            panic!("Borrowing this context! {context_tag:?}");
        }
        self.all_contexts
            .get_mut(&self.get_context_root_tag(context_tag))
    }

    pub fn get_context_root_tag(&self, ty: CsTypeTag) -> CsTypeTag {
        self.alias_context
            .get(&ty)
            .cloned()
            // .map(|t| self.get_context_root_tag(*t))
            .unwrap_or(ty)
    }

    pub(crate) fn get(&self) -> &HashMap<CsTypeTag, RustContext> {
        &self.all_contexts
    }
    pub(crate) fn get_mut(&mut self) -> &mut HashMap<CsTypeTag, RustContext> {
        &mut self.all_contexts
    }

    // Assemblies can repeat a namespace and type name. Rust only has one
    // module at that path. Use the first definition in metadata order for
    // both the file and its Cargo features, regardless of HashMap order.
    fn output_contexts(&self) -> impl Iterator<Item = &RustContext> {
        self.all_contexts
            .iter()
            .sorted_by_key(|(tag, _)| **tag)
            .map(|(_, context)| context)
            .unique_by(|context| &context.fundamental_path)
    }

    pub fn write_all(&self, config: &RustGenerationConfig) -> color_eyre::Result<()> {
        let amount = self.all_contexts.len() as f64;
        self.output_contexts().enumerate().try_for_each(|(i, c)| {
            trace!(
                "Writing {:.4}% ({}/{}) {}",
                (i as f64 / amount * 100.0),
                i,
                amount,
                c.fundamental_path.display(),
            );
            c.write(config)
        })
    }

    /// Writes the Cargo.toml file with all features
    pub fn write_feature_block(&self, config: &RustGenerationConfig) -> color_eyre::Result<()> {
        fn get_dependencies<'a>(
            iter: impl Iterator<Item = &'a RustTypeRequirement>,
            this: &RustContextCollection,
            t_self_tag: &CsTypeTag,
        ) -> Vec<CustomArc<RustFeature>> {
            iter.filter(|o| ***o != *t_self_tag)
                .filter_map(|req| {
                    let t = this.get_rust_type(**req)?;

                    // Skip compiler generated types
                    if t.is_compiler_generated {
                        return None;
                    }

                    match req {
                        RustTypeRequirement::Definition(_) => t.self_def_feature.clone(),
                        RustTypeRequirement::Implementation(_) => t.self_impl_feature.clone(),
                    }
                })
                .collect_vec()
        }

        // Group each rust type to its list of dependencies
        let dependency_graph: Vec<(&RustType, &RustContext, (Vec<_>, Vec<_>))> = self
            .output_contexts()
            // each context has types
            .flat_map(|c| c.typedef_types.values().map(move |t| (c, t)))
            // filter out types that have no feature
            .filter(|(_, t)| t.self_def_feature.is_some() && t.self_impl_feature.is_some())
            .filter(|(_, t)| !t.is_compiler_generated)
            .map(|(c, t)| {
                let def_dependencies = get_dependencies(
                    t.requirements.get_def_dependencies().iter(),
                    self,
                    &t.self_tag,
                );
                let impl_dependencies = get_dependencies(
                    t.requirements.get_impl_dependencies().iter(),
                    self,
                    &t.self_tag,
                );

                (t, c, (def_dependencies, impl_dependencies))
            })
            .collect();

        // Each namespace module is compiled only with its feature, which
        // the def feature of every type in it turns on. A namespace feature
        // turns on its parent namespace's.
        let mut namespace_features: HashMap<String, Vec<String>> = HashMap::new();

        // get def features
        // def features depend on def requirements and their namespace
        let def_feature_block = dependency_graph
            // combine all features with same name that somehow exist
            .iter()
            .map(|(t, c, (def_features, _))| {
                let feature_name = t.self_def_feature.as_ref().unwrap().name.clone();
                let namespace = c.namespace_dir(config).and_then(|dir| {
                    add_namespace_features(&mut namespace_features, dir)
                });
                let dependencies = def_features
                    .iter()
                    .map(|f| f.name.clone())
                    .chain(namespace)
                    .collect_vec();
                (feature_name, dependencies)
            })
            .collect_vec();

        // make each impl feature depend on its def feature and its impl features
        // impl features depend on def of itself and its impl requirements
        let impl_feature_block = dependency_graph
            .into_iter()
            .filter_map(|(t, _, (_, impl_features))| -> Option<_> {
                // add the def feature as a dependency
                let impl_features = std::iter::once(t.self_def_feature.clone()?)
                    .chain(impl_features)
                    .map(|f| f.name.clone())
                    .collect_vec();

                let name = t.self_impl_feature.as_ref()?.name.clone();

                Some((name, impl_features))
            })
            .collect_vec();

        // combine
        let feature_blocks = def_feature_block
            .into_iter()
            .chain(impl_feature_block)
            .unique_by(|(name, _)| name.clone())
            .chain(namespace_features)
            .map(|(name, dependencies)| {
                let formatted_dependencies = dependencies
                    .into_iter()
                    .map(|s| format!("\"{s}\""))
                    .unique()
                    // Sort so things don't break git diffs
                    .sorted()
                    .join(", ");
                format!("\"{}\" = [{}]", name, formatted_dependencies)
            })
            .unique()
            // Sort so things don't break git diffs
            .sorted()
            .join("\n");

        #[cfg(feature = "il2cpp_v39")]
        let version = "il2cpp_v39";
        #[cfg(feature = "il2cpp_v31")]
        let version = "il2cpp_v31";
        #[cfg(feature = "il2cpp_v29")]
        let version = "il2cpp_v29";
        let cargo_config = include_str!("../../../cordl_internals_rs/Cargo_template.toml")
            .replace("#il2cpp_version", version)
            .replace("#cordl_features", &feature_blocks);
        std::fs::write(
            config.cargo_config.with_file_name("rust-toolchain.toml"),
            include_str!("../../../cordl_internals_rs/rust-toolchain.toml"),
        )?;

        let mut file = File::create(&config.cargo_config)?;
        file.write_all(cargo_config.as_bytes())?;

        Ok(())
    }

    /// The def features of the types each file holds. A file is compiled
    /// only if one of them is on.
    fn file_features(&self) -> HashMap<PathBuf, Vec<String>> {
        self.output_contexts()
            .map(|c| {
                let features = c
                    .typedef_types
                    .values()
                    .filter(|t| !t.is_compiler_generated)
                    .filter_map(|t| t.self_def_feature.as_ref())
                    .map(|f| f.name.clone())
                    .sorted()
                    .dedup()
                    .collect_vec();
                (c.fundamental_path.clone(), features)
            })
            .collect()
    }

    pub fn write_namespace_modules(&self, config: &RustGenerationConfig) -> color_eyre::Result<()> {
        info!("Writing namespace modules!");

        /// Writes the `mod` lines of `dir`'s module file, and those of its
        /// subdirectories.
        ///
        /// Each line is gated by a feature: rust-analyzer loads every file a
        /// `mod` line names, even if `cfg` removes all of its items, and
        /// runs out of memory on the whole crate.
        fn make_mod_dir(
            root: &Path,
            dir: &Path,
            name: &str,
            file_features: &HashMap<PathBuf, Vec<String>>,
            namespace_features: &HashSet<String>,
        ) -> Result<(), color_eyre::eyre::Error> {
            if !dir.exists() {
                return Ok(());
            }

            let mut modules_paths = WalkDir::new(dir)
                .max_depth(1)
                .min_depth(1)
                .into_iter()
                .map(|c| c.map(|entry| entry.into_path()))
                .collect::<walkdir::Result<Vec<_>>>()?;

            // Sort so things don't break git diffs
            modules_paths.sort();

            if modules_paths.is_empty() {
                return Ok(());
            }

            let mod_path = dir.join(name).with_extension("rs");
            let mod_file = File::options()
                .truncate(false)
                .append(true)
                .create(true)
                .open(&mod_path)?;
            let mut buf_writer = BufWriter::new(mod_file);

            for module in &modules_paths {
                if module == dir || *module == mod_path {
                    continue;
                }

                if !module.exists() {
                    continue;
                }

                let file_stem = module.file_stem().unwrap().to_string_lossy();

                if module.is_dir() {
                    make_mod_dir(root, module, "mod.rs", file_features, namespace_features)?;
                    writeln!(buf_writer, "// namespace {};", file_stem)?;
                    // A namespace without a feature holds only types that
                    // are never compiled, but keep it to be safe.
                    let feature = module
                        .strip_prefix(root)
                        .ok()
                        .map(namespace_feature)
                        .filter(|f| namespace_features.contains(f));
                    if let Some(feature) = feature {
                        writeln!(buf_writer, "#[cfg(feature = \"{feature}\")]")?;
                    }
                    writeln!(buf_writer, "pub mod {};", file_stem)?;
                } else if module.extension() == Some(OsStr::new("rs")) {
                    // A file with no gated type is always compiled.
                    let cfg = file_features
                        .get(module)
                        .and_then(|features| cfg_any_feature(features));
                    writeln!(buf_writer, "// class {}; export all", file_stem)?;
                    if let Some(cfg) = &cfg {
                        writeln!(buf_writer, "{cfg}")?;
                    }
                    writeln!(buf_writer, "mod {};", file_stem)?;
                    if let Some(cfg) = &cfg {
                        writeln!(buf_writer, "{cfg}")?;
                    }
                    writeln!(buf_writer, "pub use {}::*;", file_stem)?;
                }
            }

            buf_writer.flush()?;

            Ok(())
        }

        let mod_file = File::options()
            .create(true)
            .append(true)
            .truncate(false)
            .open(config.source_path.join("lib.rs"))?;
        let mut buf_writer = BufWriter::new(mod_file);
        writeln!(
            buf_writer,
            "
        #![feature(inherent_associated_types)]

        #![allow(clippy::all)]
        #![allow(unused)]
        #![allow(non_snake_case)]
        #![allow(non_camel_case_types)]
        #![allow(non_upper_case_globals)]
        #![allow(non_ascii_idents)]
        #![allow(bad_style)]
        #![allow(clippy::module_name_repetitions)]
        #![allow(clippy::similar_names)]
        #![allow(clippy::enum_variant_names)]
        #![allow(clippy::large_enum_variant)]

        // Helpers and macros for the generated files. `#[macro_use]` must
        // come before the modules that use the macros.
        #[macro_use]
        mod __cordl;
"
        )?;
        buf_writer.flush()?;
        drop(buf_writer);

        let file_features = self.file_features();
        let namespace_features: HashSet<String> = self
            .output_contexts()
            .filter(|c| file_features.get(&c.fundamental_path).is_some_and(|f| !f.is_empty()))
            .filter_map(|c| c.namespace_dir(config))
            .flat_map(|dir| dir.ancestors().map(namespace_feature).collect_vec())
            .collect();

        make_mod_dir(
            &config.source_path,
            &config.source_path,
            "lib.rs",
            &file_features,
            &namespace_features,
        )?;

        // Written after the walk above, which would otherwise list it.
        let glue_dir = config.source_path.join("__cordl");
        std::fs::create_dir_all(&glue_dir)?;
        for (name, contents) in [
            ("mod.rs", include_str!("../../../cordl_internals_rs/glue/mod.rs")),
            ("dev.rs", include_str!("../../../cordl_internals_rs/glue/dev.rs")),
            ("release.rs", include_str!("../../../cordl_internals_rs/glue/release.rs")),
        ] {
            std::fs::write(glue_dir.join(name), contents)?;
        }

        Ok(())
    }
}

/// The feature that compiles the namespace module at `dir`, a path
/// relative to the source root, such as `UnityEngine/UI`.
fn namespace_feature(dir: &Path) -> String {
    let path = dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .join("+");
    let path: String = path
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '.') {
            true => c,
            false => '_',
        })
        .collect();
    format!("cordl_ns_{path}")
}

/// Adds the features of the namespace at `dir` and of its parents, and
/// returns the feature of `dir`. The source root itself has none.
fn add_namespace_features(features: &mut HashMap<String, Vec<String>>, dir: &Path) -> Option<String> {
    if dir.as_os_str().is_empty() {
        return None;
    }
    let feature = namespace_feature(dir);
    if !features.contains_key(&feature) {
        let parent = dir.parent().and_then(|p| add_namespace_features(features, p));
        features.insert(feature.clone(), parent.into_iter().collect());
    }
    Some(feature)
}

/// `#[cfg(...)]` true when any of `features` is on, or `None` for no
/// features.
fn cfg_any_feature(features: &[String]) -> Option<String> {
    match features {
        [] => None,
        [feature] => Some(format!("#[cfg(feature = \"{feature}\")]")),
        features => Some(format!(
            "#[cfg(any({}))]",
            features
                .iter()
                .map(|f| format!("feature = \"{f}\""))
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brocolib::global_metadata::TypeDefinitionIndex;

    #[test]
    fn namespace_features_turn_on_their_parents() {
        let mut features = HashMap::new();
        let feature = add_namespace_features(&mut features, Path::new("UnityEngine/UI"));
        assert_eq!(feature.as_deref(), Some("cordl_ns_UnityEngine+UI"));
        assert_eq!(features["cordl_ns_UnityEngine+UI"], ["cordl_ns_UnityEngine"]);
        assert!(features["cordl_ns_UnityEngine"].is_empty());
        assert_eq!(add_namespace_features(&mut features, Path::new("")), None);
        assert_eq!(namespace_feature(Path::new("A b/C<1>")), "cordl_ns_A_b+C_1_");
    }

    #[test]
    fn file_cfg_needs_any_type_feature() {
        assert_eq!(cfg_any_feature(&[]), None);
        assert_eq!(
            cfg_any_feature(&["a".to_owned()]).as_deref(),
            Some(r#"#[cfg(feature = "a")]"#)
        );
        assert_eq!(
            cfg_any_feature(&["a".to_owned(), "b".to_owned()]).as_deref(),
            Some(r#"#[cfg(any(feature = "a", feature = "b"))]"#)
        );
    }

    #[test]
    fn duplicate_modules_use_metadata_order() {
        let mut collection = RustContextCollection::default();
        for index in [10, 3, 7] {
            let path = if index == 7 { "Other" } else { "Shared" };
            collection.all_contexts.insert(
                TypeDefinitionIndex::new(index).into(),
                RustContext {
                    fundamental_path: path.into(),
                    typedef_types: HashMap::new(),
                    typealias_types: HashSet::new(),
                },
            );
        }

        let mut contexts = collection.output_contexts();
        let first = &collection.all_contexts[&TypeDefinitionIndex::new(3).into()];
        assert!(std::ptr::eq(contexts.next().unwrap(), first));
        assert_eq!(
            contexts.next().unwrap().fundamental_path,
            std::path::Path::new("Other")
        );
        assert!(contexts.next().is_none());
    }
}
