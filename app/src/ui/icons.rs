//! The icons the window uses. Only the ones listed here are built into the
//! app, so an icon used anywhere in `ui` must be on this list (a test checks
//! that each one loads).

pub use gpui_kit::assets::IconName as Ic;

macro_rules! icons {
    ($($name:ident),* $(,)?) => {
        gpui_kit::assets::icon_assets!(pub AppIcons, [$($name),*]);

        #[cfg(test)]
        const ALL: &[Ic] = &[$(Ic::$name),*];
    };
}

icons![
    Archive,
    BadgeCheck,
    Bot,
    Check,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    CircleAlert,
    CircleArrowUp,
    Clock,
    Compass,
    Copy,
    Download,
    ExternalLink,
    Eye,
    FileText,
    Folder,
    FolderOpen,
    FolderPlus,
    Github,
    Folders,
    GitBranch,
    Globe,
    Heart,
    Languages,
    HeartPulse,
    Import,
    Info,
    Layers,
    LayoutGrid,
    Lightbulb,
    LayoutDashboard,
    ListChecks,
    ListX,
    Mail,
    Package,
    Pencil,
    Plus,
    Puzzle,
    RefreshCw,
    RotateCw,
    Search,
    Share,
    ShieldCheck,
    Sparkles,
    SquareTerminal,
    Star,
    Tags,
    Trash,
    TriangleAlert,
    Zap,
];

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::AssetSource;

    #[test]
    fn every_listed_icon_is_built_in() {
        for icon in ALL {
            let path = gpui_kit::assets::IconNamed::path(*icon);
            assert!(
                matches!(AppIcons.load(&path), Ok(Some(_))),
                "{path} is not built in"
            );
        }
    }
}
