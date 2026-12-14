pub mod dupes;
pub mod executor;
pub mod rule;
pub mod scanner;
pub mod treemap;

pub use dupes::{DuplicateFinder, DuplicateGroup, DuplicateReport, LargeFile};
pub use executor::{CleanExecutionOutput, CleanerExecutor};
pub use rule::{CleanerRule, RuleEngine, RuleFile};
pub use scanner::{CategoryScanResult, ParallelScanner, Previews, RuleScanResult, ScanSummary};
pub use treemap::{Rect, TreemapKind, TreemapNode, build_treemap, squarify};

#[cfg(test)]
include!("../../test-support/isolated.rs");
