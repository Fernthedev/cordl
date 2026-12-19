use brocolib::{Metadata, global_metadata::Il2CppTypeDefinition, runtime_metadata::Il2CppTypeEnum};
use itertools::Itertools;

use crate::{
    data::type_resolver::{ResolvedType, ResolvedTypeData, TypeUsage},
    generate::{
        cpp::cpp_type::CppTypeRequirements, metadata::CordlMetadata, offsets::get_sizeof_type,
        type_extensions::TypeDefinitionExtensions,
    },
};

use super::{
    cpp_context_collection::CppContextCollection,
    cpp_members::{CppForwardDeclare, CppInclude},
    cpp_name_components::CppNameComponents,
    cpp_type::CppType,
    handlers::unity,
};

pub const VALUE_WRAPPER_TYPE: &str = "::ValueW";
pub const IL2CPP_OBJECT_TYPE: &str = "Il2CppObject";

pub struct CppNameResolver<'a, 'b> {
    pub cordl_metadata: &'a CordlMetadata<'b>,
    pub collection: &'a CppContextCollection,
}

impl<'b> CppNameResolver<'_, 'b> {
    /// Resolves a name for a given ResolvedType
    /// # Arguments
    /// * `declaring_cpp_type` - The CppType that is requesting the type resolution
    /// * `ty` - The ResolvedType to resolve
    /// * `type_usage` - The usage context for the type
    /// * `hard_include` - Whether to add a hard include or just a forward declare
    /// # Returns
    /// A CppNameComponents representing the resolved type
    pub fn resolve_name(
        &self,
        declaring_cpp_type: &mut CppType,
        ty: &ResolvedType,
        type_usage: TypeUsage,
        hard_include: bool,
    ) -> CppNameComponents {
        let metadata = self.cordl_metadata;
        match &ty.data {
            ResolvedTypeData::Array(array_type) => {
                let generic =
                    self.resolve_name(declaring_cpp_type, array_type, type_usage, hard_include);
                let generic_formatted = generic.combine_all();

                declaring_cpp_type.requirements.needs_arrayw_include();

                CppNameComponents {
                    name: "ArrayW".into(),
                    namespace: Some("".into()),
                    generics: Some(vec![generic_formatted.clone()]),
                    is_pointer: false,
                    ..Default::default()
                }
            }
            ResolvedTypeData::GenericInst(resolved_type, vec) => {
                let type_def_name_components =
                    self.resolve_name(declaring_cpp_type, resolved_type, type_usage, hard_include);
                let generic_types_formatted = vec
                    .iter()
                    .map(|(r, inc)| {
                        self.resolve_name(
                            declaring_cpp_type,
                            r,
                            TypeUsage::GenericArg,
                            *inc && hard_include,
                        )
                    })
                    .map(|n| n.combine_all())
                    .collect_vec();

                // add generics to type def
                CppNameComponents {
                    generics: Some(generic_types_formatted),
                    ..type_def_name_components
                }
            }
            ResolvedTypeData::GenericArg(gen_param_idx, _arg_idx) => {
                let generic_param =
                    &metadata.metadata.global_metadata.generic_parameters[*gen_param_idx];

                generic_param.name(metadata.metadata).to_string().into()
            }
            ResolvedTypeData::GenericMethodArg(_method_index, gen_param_idx, _method_arg) => {
                let generic_param =
                    &metadata.metadata.global_metadata.generic_parameters[*gen_param_idx];

                // let arg = declaring_cpp_type
                //     .method_generic_instantiation_map
                //     .get(&method_index)
                //     .and_then(|v| v.get(method_arg as usize));

                generic_param.name(metadata.metadata).to_string().into()
            }
            ResolvedTypeData::Ptr(resolved_type) => {
                let generic_formatted =
                    self.resolve_name(declaring_cpp_type, resolved_type, type_usage, hard_include);

                generic_formatted.as_pointer()
            }
            ResolvedTypeData::Type(resolved_tag) => self.resolve_type(
                resolved_tag,
                declaring_cpp_type,
                metadata,
                hard_include,
                type_usage,
            ),
            // ArrayW resolves only vectors. Keep the object fallback for ranked arrays in C++.
            ResolvedTypeData::RankedArray { .. }
            | ResolvedTypeData::Primitive(Il2CppTypeEnum::Object) => self.resolve_type(
                &metadata.object_tdi.into(),
                declaring_cpp_type,
                metadata,
                hard_include,
                type_usage,
            ),
            ResolvedTypeData::Primitive(il2_cpp_type_enum) => {
                let requirements = &mut declaring_cpp_type.requirements;

                match il2_cpp_type_enum {
                    Il2CppTypeEnum::I1
                    | Il2CppTypeEnum::U1
                    | Il2CppTypeEnum::I2
                    | Il2CppTypeEnum::U2
                    | Il2CppTypeEnum::I4
                    | Il2CppTypeEnum::U4
                    | Il2CppTypeEnum::I8
                    | Il2CppTypeEnum::U8
                    | Il2CppTypeEnum::I
                    | Il2CppTypeEnum::U => {
                        requirements.needs_int_include();
                    }
                    Il2CppTypeEnum::R4 | Il2CppTypeEnum::R8 => {
                        requirements.needs_math_include();
                    }
                    _ => (),
                };

                let s: String = match il2_cpp_type_enum {
                    Il2CppTypeEnum::I1 => "int8_t".to_string(),
                    Il2CppTypeEnum::I2 => "int16_t".to_string(),
                    Il2CppTypeEnum::I4 => "int32_t".to_string(),
                    Il2CppTypeEnum::I8 => "int64_t".to_string(),
                    Il2CppTypeEnum::U1 => "uint8_t".to_string(),
                    Il2CppTypeEnum::U2 => "uint16_t".to_string(),
                    Il2CppTypeEnum::U4 => "uint32_t".to_string(),
                    Il2CppTypeEnum::U8 => "uint64_t".to_string(),

                    Il2CppTypeEnum::R4 => "float_t".to_string(),
                    Il2CppTypeEnum::R8 => "double_t".to_string(),

                    Il2CppTypeEnum::Void => "void".to_string(),
                    Il2CppTypeEnum::Boolean => "bool".to_string(),
                    Il2CppTypeEnum::Char => "char16_t".to_string(),

                    Il2CppTypeEnum::String => {
                        requirements.needs_stringw_include();
                        "::StringW".to_string()
                    }

                    _ => panic!("Unsupported type {il2_cpp_type_enum:#?}"),
                };
                CppNameComponents::from(s)
            }
            ResolvedTypeData::Blacklisted(cs_type_tag) => {
                let td = &metadata.metadata.global_metadata.type_definitions[cs_type_tag.get_tdi()];

                let size = get_sizeof_type(
                    cs_type_tag.get_tdi(),
                    cs_type_tag
                        .get_generic_inst(metadata.metadata)
                        .map(|g| g.types.as_slice()),
                    metadata,
                );

                Self::wrapper_type_for_tdi(
                    td,
                    size,
                    &mut declaring_cpp_type.requirements,
                    metadata.metadata,
                )
            }
            ResolvedTypeData::ByRef(resolved_type) => {
                let generic =
                    self.resolve_name(declaring_cpp_type, resolved_type, type_usage, hard_include);
                let generic_formatted = generic.combine_all();

                CppNameComponents {
                    name: "by_ref".into(),
                    namespace: Some("".into()),
                    generics: Some(vec![generic_formatted.clone()]),
                    is_pointer: false,
                    ..Default::default()
                }
            }
            ResolvedTypeData::ByRefConst(resolved_type) => {
                let generic =
                    self.resolve_name(declaring_cpp_type, resolved_type, type_usage, hard_include);
                let generic_formatted = generic.combine_all();

                CppNameComponents {
                    name: "by_ref".into(),
                    namespace: Some("".into()),
                    generics: Some(vec![format!("{generic_formatted} const")]),
                    is_pointer: false,
                    ..Default::default()
                }
            }
        }
    }

    /// Resolves a type, adding includes/forward declares as necessary
    /// # Arguments
    /// * `resolved_tag` - The type tag to resolve
    /// * `declaring_cpp_type` - The CppType that is requesting the type resolution
    /// * `metadata` - The CordlMetadata for the current generation
    /// * `hard_include` - Whether to add a hard include or just a forward declare
    /// * `type_usage` - The usage context for the type
    pub fn resolve_type(
        &self,
        resolved_tag: &crate::generate::cs_type_tag::CsTypeTag,
        declaring_cpp_type: &mut CppType,
        metadata: &CordlMetadata<'b>,
        hard_include: bool,
        type_usage: TypeUsage,
    ) -> CppNameComponents {
        if *resolved_tag == declaring_cpp_type.self_tag {
            return self.resolve_redirect(declaring_cpp_type, type_usage);
        }
        let resolved_context_root_tag = self.collection.get_context_root_tag(*resolved_tag);
        let self_context_root_tag = self
            .collection
            .get_context_root_tag(declaring_cpp_type.self_tag);
        let incl_context = self
            .collection
            .get_context(*resolved_tag)
            .unwrap_or_else(|| panic!("Unable to find type {resolved_tag:#?}"));
        let incl_ty = self
            .collection
            .get_cpp_type(*resolved_tag)
            .unwrap_or_else(|| {
                let td =
                    &metadata.metadata.global_metadata.type_definitions[resolved_tag.get_tdi()];

                println!(
                    "ty {resolved_tag:#?} vs aliased {:#?}",
                    self.collection.alias_context.get(resolved_tag)
                );
                println!("{}", incl_context.fundamental_path.display());
                panic!(
                    "Unable to find type {resolved_tag:#?} {}",
                    td.full_name(metadata.metadata, true)
                );
            });
        if hard_include {
            declaring_cpp_type.requirements.add_dependency(incl_ty);
        }
        let is_own_context = resolved_context_root_tag == self_context_root_tag;
        if !is_own_context {
            match hard_include {
                // can add include
                true => {
                    declaring_cpp_type.requirements.add_def_include(
                        Some(incl_ty),
                        CppInclude::new_context_typedef(incl_context),
                    );
                    declaring_cpp_type.requirements.add_impl_include(
                        Some(incl_ty),
                        CppInclude::new_context_typeimpl(incl_context),
                    );
                }
                // add forward declare
                false => {
                    declaring_cpp_type.requirements.add_forward_declare((
                        CppForwardDeclare::from_cpp_type(incl_ty),
                        CppInclude::new_context_typedef(incl_context),
                    ));
                }
            }
        }
        self.resolve_redirect(incl_ty, type_usage)
    }

    /// Resolves any redirects for special types like UnityEngine.Object
    /// # Arguments
    /// * `incl_ty` - The CppType to resolve redirects for
    /// * `type_usage` - The usage context for the type
    /// # Returns
    /// A CppNameComponents representing the resolved type
    fn resolve_redirect(&self, incl_ty: &CppType, type_usage: TypeUsage) -> CppNameComponents {
        let mut name_components = incl_ty.cpp_name_components.clone();
        name_components = unity::unity_object_resolve_handler(
            name_components,
            incl_ty,
            self.cordl_metadata,
            type_usage,
        );
        name_components
    }

    fn wrapper_type_for_tdi(
        td: &Il2CppTypeDefinition,
        size: u32,
        requirements: &mut CppTypeRequirements,
        metadata: &Metadata,
    ) -> CppNameComponents {
        if td.is_value_type() {
            requirements.add_def_include(
                None,
                CppInclude::new_exact("beatsaber-hook/valuew.hpp"),
            );
            let name_components = td.get_name_components(metadata);
            let namespace = name_components.namespace.clone().unwrap_or_default();
            let combined_name = match &name_components.declaring_types {
                None => name_components.name.clone(),
                Some(declaring_types) => format!(
                    "{}/{}",
                    declaring_types.join("/"),
                    name_components.name.clone()
                ),
            };
            return format!("{VALUE_WRAPPER_TYPE}<{size}, \"{namespace}\", \"{combined_name}\">").into();
        }

        il2cpp_object_name_component()
    }
}

fn il2cpp_object_name_component() -> CppNameComponents {
    CppNameComponents {
        name: IL2CPP_OBJECT_TYPE.to_string(),
        is_pointer: true,
        generics: None,
        namespace: None,
        declaring_types: None,
    }
}
