//! Source-accessible template contracts retained in folded exported constants.

use super::{AstModuleEnvironmentBuilder, PublicSurfaceWalk, PublicTypeLeak};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, StoredConstTemplate, try_visit_payload_children,
};
use crate::compiler_frontend::folded_template::TemplateContractSite;

impl AstModuleEnvironmentBuilder<'_, '_> {
    /// Only folded values with a structural contract need to participate in the surface walk.
    pub(super) fn unvisited_template_payload(
        &self,
        value: Option<ConstValueId>,
        walk: &mut PublicSurfaceWalk<'_>,
    ) -> Option<&ConstValuePayload> {
        let values = &self.context.const_values;
        let mut value = value?;
        loop {
            values.stored_template_escape(value, true)?;
            if !walk.visited_template_values.insert(value) {
                return None;
            }
            match values.payload(value)? {
                ConstValuePayload::Coerced(inner) => value = *inner,
                payload => return Some(payload),
            }
        }
    }

    /// An ordinary value type can omit a wrapper or insert contract. Continue through folded
    /// values when the ordinary type check did not already walk their members together.
    pub(super) fn public_value_template_leak(
        &self,
        value: Option<ConstValueId>,
        walk: &mut PublicSurfaceWalk<'_>,
    ) -> Option<PublicTypeLeak<'_>> {
        let payload = self.unvisited_template_payload(value, walk)?;
        match payload {
            ConstValuePayload::Template { template, .. } => {
                self.template_contract_leak(template, walk)
            }
            ConstValuePayload::Record(fields) | ConstValuePayload::Choice { fields, .. } => {
                for field in fields {
                    if !self.type_environment.is_private_field(field.name)
                        && let Some(leak) = self.public_value_template_leak(Some(field.value), walk)
                    {
                        return Some(leak);
                    }
                }
                None
            }
            _ => try_visit_payload_children(payload, |child| {
                match self.public_value_template_leak(Some(child), walk) {
                    Some(leak) => Err(leak),
                    None => Ok(()),
                }
            })
            .err(),
        }
    }

    fn template_contract_leak<'a>(
        &self,
        template: &'a StoredConstTemplate,
        walk: &mut PublicSurfaceWalk<'_>,
    ) -> Option<PublicTypeLeak<'a>> {
        let (type_id, contract_site) = template.pattern().find_contract_type(|&type_id| {
            self.public_type_leak_at(type_id, None, None, walk)
                .map(|leak| leak.type_id)
        })?;
        let sites = template.sites();
        let occurrence = sites.and_then(|sites| match contract_site {
            TemplateContractSite::Template => None,
            TemplateContractSite::Receiver(index) => sites
                .receivers
                .get(index)
                .map(|site| (site.span, &site.owner)),
            TemplateContractSite::Declaration(index) => sites
                .declarations
                .get(index)
                .map(|site| (site.span, &site.owner)),
            TemplateContractSite::Check(index) => {
                sites.checks.get(index).map(|site| (site.span, &site.owner))
            }
        });
        let (span, owner) = match occurrence {
            Some((Some(span), owner)) => (Some(span), owner.as_ref()),
            _ => (
                sites.and_then(|site| site.declaration),
                sites.and_then(|site| site.owner.as_ref()),
            ),
        };
        Some(PublicTypeLeak {
            type_id,
            span,
            span_owner: owner,
        })
    }
}
