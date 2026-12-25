//! FieldWrite → assignment to a member: `obj.name = value`.

use crate::estree::Expr;
use crate::shir_nodes::FieldWrite;

pub(crate) fn render(node: &FieldWrite) -> Option<Expr> {
    let computed = node.name.parse::<u64>().is_ok();
    let property = if computed {
        Box::new(Expr::Literal {
            value: serde_json::Value::from(node.name.parse::<u64>().ok()?),
            raw: None,
            regex: None,
        })
    } else {
        Box::new(Expr::Identifier { name: node.name.clone() })
    };
    let left = Expr::MemberExpression {
        object: Box::new(crate::shir::expr_to_estree_pub(&node.object)),
        property,
        computed,
        optional: false,
    };
    Some(Expr::AssignmentExpression {
        operator: "=".to_string(),
        left: Box::new(left),
        right: Box::new(crate::shir::expr_to_estree_pub(&node.value)),
    })
}