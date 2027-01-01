pub mod analyzer;
pub mod architecture;
pub mod dependencies;
pub mod evidence_reporting;
pub mod findings;
pub mod import_resolution;
pub mod imports;
pub mod module_index;
pub mod python;
pub mod structural;
pub mod structural_index;
pub mod symbols;
pub mod test_gaps;
pub mod tree_sitter_languages;

// An owned iterator lets each DFS frame resume without borrowing a local cursor.
fn named_children(
    node: tree_sitter::Node<'_>,
) -> impl DoubleEndedIterator<Item = tree_sitter::Node<'_>> {
    let count =
        u32::try_from(node.named_child_count()).expect("Tree-sitter child count exceeds u32");
    (0..count).map(move |index| node.named_child(index).expect("valid named child index"))
}
