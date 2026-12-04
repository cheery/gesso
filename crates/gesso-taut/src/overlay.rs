//! Clickable Taut workbench overlays (Workbench Toolbar, ANDON halt banner, Kanban REVIEW card,
//! DIFF/RELOAD preview drawer, SNAPSHOTS/TX drawer, FAULTS drawer, WATCH ticker) and
//! animated active-pull Bezier pulses rendered inside Gesso's single `wgpu::RenderPass`.

use gesso_core::{Camera2D, Color, FontFamily, Scene, Viewport, WorldRect, eval_cubic};
use gesso_layout::SpatialWorkspace;
use gesso_window::hud_bar_screen_rect;

use crate::mapper::{EdgeMeta, LogFilter, MicroPaneMode};
use crate::protocol::TautSnapshot;

/// Mutually exclusive center-right workbench drawer so panels never overlap each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveDrawer {
    #[default]
    None,
    Diff,
    Snapshots,
    Faults,
    Ops,
}

/// RPC verb selected inside the `ActiveDrawer::Ops` action drawer (`SPEC-014`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpsMode {
    #[default]
    Call,
    React,
    StepCommit,
    StepDryRun,
}

impl OpsMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Call => "CALL",
            Self::React => "REACT",
            Self::StepCommit => "STEP",
            Self::StepDryRun => "STEP dry",
        }
    }

    pub fn default_payload(self, node: &str) -> String {
        match self {
            Self::Call => "status".to_string(),
            Self::React => format!("0,0 until=10 {node}.x=42"),
            Self::StepCommit => "checkpoint".to_string(),
            Self::StepDryRun => "dry-check".to_string(),
        }
    }
}

/// Which inline text input inside the Taut workbench currently captures typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpsInputFocus {
    #[default]
    None,
    OpsPayload,
    LogQuery,
}

/// Interactive UI state owned by `TautCanvasHook` and passed to layout/rendering/hit-testing.
#[derive(Debug, Clone)]
pub struct WorkbenchUiState {
    pub active_drawer: ActiveDrawer,
    pub micro_pane_mode: MicroPaneMode,
    pub hovered_action: Option<WorkbenchAction>,
    pub ops_mode: OpsMode,
    pub ops_payload: String,
    pub ops_focus: OpsInputFocus,
    pub ops_last_command: Option<String>,
    pub ops_last_reply: Vec<String>,
    pub ops_last_ok: bool,
    pub log_filter: LogFilter,
    pub watch_dropped_total: u64,
}

impl Default for WorkbenchUiState {
    fn default() -> Self {
        Self {
            active_drawer: ActiveDrawer::None,
            micro_pane_mode: MicroPaneMode::Combined,
            hovered_action: None,
            ops_mode: OpsMode::Call,
            ops_payload: "status".to_string(),
            ops_focus: OpsInputFocus::None,
            ops_last_command: None,
            ops_last_reply: Vec::new(),
            ops_last_ok: true,
            log_filter: LogFilter::default(),
            watch_dropped_total: 0,
        }
    }
}

/// Typed action triggered by clicking a screen-pinned overlay button or a card header pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkbenchAction {
    TogglePin(String),
    ApproveReview(u64),
    RejectReview(u64),
    ToggleAndon,
    CycleMicroPane,
    TakeSnapshot(String),
    RestoreSnapshot { node: String, snap_id: String },
    TxBegin(String),
    TxBeginSubgraph(String),
    TxCommit(String),
    TxRollback(String),
    ToggleDiffDrawer,
    ToggleSnapshotsDrawer,
    ToggleFaultsDrawer,
    ToggleOpsDrawer,
    SetOpsMode(OpsMode),
    FocusOpsPayload,
    FocusLogQuery,
    CycleOpsPreset,
    ExecuteOps,
    CycleLogSeverity,
    ClearLogFilter,
    CloseDrawer,
    ApplyReload,
    UndoReload,
    RefreshDiff,
}

/// Screen-space clickable button emitted in exact parity with `hit_test_overlay`.
#[derive(Debug, Clone)]
pub struct OverlayButton {
    pub rect: [f64; 4],
    pub label: String,
    pub action: WorkbenchAction,
    pub bg: Color,
    pub border: Color,
    pub text_color: Color,
}

/// Screen-space geometry `[x, y, w, h]` for all Taut auxiliary overlay panels and buttons.
#[derive(Debug, Clone)]
pub struct OverlayScreenLayout {
    pub hud: [f64; 4],
    pub toolbar: [f64; 4],
    pub andon: [f64; 4],
    pub drawer: Option<[f64; 4]>,
    pub watch: [f64; 4],
    pub review: [f64; 4],
    pub buttons: Vec<OverlayButton>,
}

/// Compute non-overlapping screen-space rectangles for default (no drawer) overlays.
pub fn compute_overlay_layout(vp: Viewport, ui_scale: f64) -> OverlayScreenLayout {
    let empty_snap = crate::protocol::demo_diamond_snapshot(false);
    let ui = WorkbenchUiState::default();
    compute_workbench_layout(vp, ui_scale, &empty_snap, Some("source"), &ui)
}

/// Compute non-overlapping screen-space rectangles and clickable buttons for the full workbench.
pub fn compute_workbench_layout(
    vp: Viewport,
    ui_scale: f64,
    snapshot: &TautSnapshot,
    selected_node: Option<&str>,
    ui: &WorkbenchUiState,
) -> OverlayScreenLayout {
    let s = ui_scale.clamp(0.75, 3.5);
    let margin = 10.0 * s;
    let gap = 7.0 * s;
    let hud = hud_bar_screen_rect(vp, s);

    // 1. Top Workbench Toolbar strictly below HUD
    let toolbar_y = hud[1] + hud[3] + gap;
    let toolbar_w = (vp.width as f64 - margin * 2.0).max(240.0);
    let toolbar_h = (32.0 * s).min(vp.height as f64 * 0.11);
    let toolbar = [margin, toolbar_y, toolbar_w, toolbar_h];

    // 2. Red ANDON HALTED banner strictly below Toolbar
    let andon_y = toolbar[1] + toolbar[3] + gap;
    let andon_w = toolbar_w;
    let andon_h = (56.0 * s).min(vp.height as f64 * 0.14);
    let andon = [margin, andon_y, andon_w, andon_h];

    // 3. Bottom row: WATCH (left) and REVIEW (right) never collide horizontally
    let usable_bottom_w = (vp.width as f64 - margin * 2.0 - gap).max(200.0);
    let max_watch_w = usable_bottom_w * 0.46;
    let max_review_w = usable_bottom_w * 0.53;

    let watch_w = (440.0 * s).min(max_watch_w).max(120.0);
    let watch_h = (108.0 * s).min((vp.height as f64) * 0.24);
    let watch_y = (vp.height as f64 - watch_h - margin).max(andon_y + gap);
    let watch = [margin, watch_y, watch_w, watch_h];

    let review_w = (500.0 * s).min(max_review_w).max(140.0);
    let review_h = (144.0 * s).min((vp.height as f64) * 0.28);
    let review_x = (vp.width as f64 - review_w - margin).max(watch[0] + watch[2] + gap);
    let review_y = (vp.height as f64 - review_h - margin).max(andon_y + gap);
    let review = [review_x, review_y, review_w, review_h];

    // 4. Optional mutually-exclusive Drawer strictly between top stack and bottom row
    let drawer = if ui.active_drawer != ActiveDrawer::None {
        let top_anchor = if snapshot.andon.halted {
            andon[1] + andon[3] + gap
        } else {
            toolbar[1] + toolbar[3] + gap
        };
        let bottom_limit = watch[1].min(review[1]) - gap;
        let avail_h = (bottom_limit - top_anchor).max(72.0);
        let drawer_h = (260.0 * s).min(avail_h);
        let drawer_w = (560.0 * s).min(toolbar_w).max(260.0);
        let drawer_x = (vp.width as f64 - margin - drawer_w).max(margin);
        Some([drawer_x, top_anchor, drawer_w, drawer_h])
    } else {
        None
    };

    // 5. Build clickable buttons with exact non-overlapping bounds
    let mut buttons = Vec::new();
    build_toolbar_buttons(&mut buttons, toolbar, s, snapshot, selected_node, ui);
    if snapshot.andon.halted {
        build_andon_buttons(&mut buttons, andon, s);
    }
    if let Some(rev) = snapshot.pending_reviews().first() {
        build_review_buttons(&mut buttons, review, s, rev.review_id, rev.kind == "reload" || snapshot.active_diff.is_some());
    }
    if let Some(dr) = drawer {
        build_drawer_buttons(&mut buttons, dr, s, snapshot, selected_node, ui);
    }

    OverlayScreenLayout {
        hud,
        toolbar,
        andon,
        drawer,
        watch,
        review,
        buttons,
    }
}

struct BtnSpec {
    label: String,
    pref_w: f64,
    action: WorkbenchAction,
    bg: Color,
    border: Color,
    text_color: Color,
}

fn pref_btn_w(label: &str, s: f64) -> f64 {
    ((label.chars().count() as f64) * 7.8 + 16.0).max(44.0) * s
}

fn layout_button_row(
    out: &mut Vec<OverlayButton>,
    x0: f64,
    y0: f64,
    avail_w: f64,
    btn_h: f64,
    gap: f64,
    specs: Vec<BtnSpec>,
) {
    if specs.is_empty() || avail_w <= 4.0 {
        return;
    }
    let total_gaps = gap * (specs.len().saturating_sub(1) as f64);
    let total_pref: f64 = specs.iter().map(|b| b.pref_w).sum::<f64>() + total_gaps;
    let scale = if total_pref > avail_w && total_pref > 1.0 {
        avail_w / total_pref
    } else {
        1.0
    };
    let eff_gap = gap * scale;
    let mut cursor_x = x0;
    for spec in specs {
        let w = (spec.pref_w * scale).max(12.0);
        let clamped_w = w.min((x0 + avail_w - cursor_x).max(0.0));
        if clamped_w >= 10.0 {
            out.push(OverlayButton {
                rect: [cursor_x, y0, clamped_w, btn_h],
                label: spec.label,
                action: spec.action,
                bg: spec.bg,
                border: spec.border,
                text_color: spec.text_color,
            });
        }
        cursor_x += clamped_w + eff_gap;
    }
}

fn build_toolbar_buttons(
    out: &mut Vec<OverlayButton>,
    tb: [f64; 4],
    s: f64,
    snapshot: &TautSnapshot,
    selected_node: Option<&str>,
    ui: &WorkbenchUiState,
) {
    let pad_x = 8.0 * s;
    let pad_y = 4.0 * s;
    let btn_h = (tb[3] - pad_y * 2.0).max(14.0);
    let btn_y = tb[1] + (tb[3] - btn_h) * 0.5;
    let mut specs = Vec::new();

    if let Some(node_name) = selected_node {
        let st = snapshot.status.nodes.iter().find(|n| n.node == node_name);
        let is_pinned = st.is_some_and(|n| n.pinned);
        let has_tx = st.and_then(|n| n.tx.as_ref()).is_some();
        let snap_count = snapshot
            .snapshots
            .get(node_name)
            .map(Vec::len)
            .unwrap_or(0);

        let pin_label = if is_pinned {
            format!("Unpin {node_name}")
        } else {
            format!("Pin {node_name}")
        };
        specs.push(BtnSpec {
            pref_w: pref_btn_w(&pin_label, s).min(150.0 * s),
            label: pin_label,
            action: WorkbenchAction::TogglePin(node_name.to_string()),
            bg: if is_pinned {
                Color::rgba(14, 116, 144, 175)
            } else {
                Color::rgba(30, 41, 59, 230)
            },
            border: if is_pinned {
                Color::from_hex(0x38BDF8)
            } else {
                Color::from_hex(0x64748B)
            },
            text_color: Color::from_hex(0xF8FAFC),
        });

        let pane_label = format!("Pane:{}", ui.micro_pane_mode.short_label());
        specs.push(BtnSpec {
            pref_w: pref_btn_w(&pane_label, s),
            label: pane_label,
            action: WorkbenchAction::CycleMicroPane,
            bg: Color::rgba(30, 41, 59, 230),
            border: Color::from_hex(0x6366F1),
            text_color: Color::from_hex(0xE0E7FF),
        });

        specs.push(BtnSpec {
            pref_w: pref_btn_w("+Snap", s),
            label: "+Snap".to_string(),
            action: WorkbenchAction::TakeSnapshot(node_name.to_string()),
            bg: Color::rgba(15, 118, 110, 165),
            border: Color::from_hex(0x2DD4BF),
            text_color: Color::from_hex(0xF0FDFA),
        });

        let snaps_label = format!("Snaps({snap_count})");
        specs.push(BtnSpec {
            pref_w: pref_btn_w(&snaps_label, s),
            label: snaps_label,
            action: WorkbenchAction::ToggleSnapshotsDrawer,
            bg: if ui.active_drawer == ActiveDrawer::Snapshots {
                Color::rgba(13, 148, 136, 220)
            } else {
                Color::rgba(30, 41, 59, 230)
            },
            border: Color::from_hex(0x2DD4BF),
            text_color: Color::from_hex(0xCCFBF1),
        });

        if has_tx {
            specs.push(BtnSpec {
                pref_w: pref_btn_w("TX Commit", s),
                label: "TX Commit".to_string(),
                action: WorkbenchAction::TxCommit(node_name.to_string()),
                bg: Color::rgba(21, 128, 61, 200),
                border: Color::from_hex(0x4ADE80),
                text_color: Color::from_hex(0xF0FDF4),
            });
            specs.push(BtnSpec {
                pref_w: pref_btn_w("TX Rollback", s),
                label: "TX Rollback".to_string(),
                action: WorkbenchAction::TxRollback(node_name.to_string()),
                bg: Color::rgba(185, 28, 28, 200),
                border: Color::from_hex(0xF87171),
                text_color: Color::from_hex(0xFEF2F2),
            });
        } else {
            specs.push(BtnSpec {
                pref_w: pref_btn_w("TX Begin", s),
                label: "TX Begin".to_string(),
                action: WorkbenchAction::TxBegin(node_name.to_string()),
                bg: Color::rgba(146, 64, 14, 190),
                border: Color::from_hex(0xF59E0B),
                text_color: Color::from_hex(0xFEF3C7),
            });
            specs.push(BtnSpec {
                pref_w: pref_btn_w("TX Sub", s),
                label: "TX Sub".to_string(),
                action: WorkbenchAction::TxBeginSubgraph(node_name.to_string()),
                bg: Color::rgba(120, 53, 15, 180),
                border: Color::from_hex(0xD97706),
                text_color: Color::from_hex(0xFDE68A),
            });
        }
    }

    let has_diff = snapshot.active_diff.is_some();
    let diff_label = if has_diff { "Diff *" } else { "Diff" }.to_string();
    specs.push(BtnSpec {
        pref_w: pref_btn_w(&diff_label, s),
        label: diff_label,
        action: WorkbenchAction::ToggleDiffDrawer,
        bg: if ui.active_drawer == ActiveDrawer::Diff {
            Color::rgba(180, 83, 9, 230)
        } else if has_diff {
            Color::rgba(120, 53, 15, 195)
        } else {
            Color::rgba(30, 41, 59, 230)
        },
        border: Color::from_hex(0xF59E0B),
        text_color: Color::from_hex(0xFEF3C7),
    });

    let fault_n = snapshot.faults.len().max(snapshot.status.faults);
    let faults_label = format!("Faults({fault_n})");
    specs.push(BtnSpec {
        pref_w: pref_btn_w(&faults_label, s),
        label: faults_label,
        action: WorkbenchAction::ToggleFaultsDrawer,
        bg: if ui.active_drawer == ActiveDrawer::Faults {
            Color::rgba(185, 28, 28, 225)
        } else if fault_n > 0 {
            Color::rgba(127, 29, 29, 210)
        } else {
            Color::rgba(30, 41, 59, 230)
        },
        border: if fault_n > 0 {
            Color::from_hex(0xF87171)
        } else {
            Color::from_hex(0x475569)
        },
        text_color: Color::from_hex(0xF8FAFC),
    });

    let ops_label = "Ops".to_string();
    specs.push(BtnSpec {
        pref_w: pref_btn_w(&ops_label, s),
        label: ops_label,
        action: WorkbenchAction::ToggleOpsDrawer,
        bg: if ui.active_drawer == ActiveDrawer::Ops {
            Color::rgba(3, 105, 161, 235)
        } else {
            Color::rgba(30, 41, 59, 230)
        },
        border: Color::from_hex(0x38BDF8),
        text_color: Color::from_hex(0xE0F2FE),
    });

    let log_label = format!("Log:{}", ui.log_filter.severity.short_label());
    specs.push(BtnSpec {
        pref_w: pref_btn_w(&log_label, s),
        label: log_label,
        action: WorkbenchAction::CycleLogSeverity,
        bg: if ui.log_filter.is_active() {
            Color::rgba(124, 45, 18, 225)
        } else {
            Color::rgba(30, 41, 59, 230)
        },
        border: if ui.log_filter.is_active() {
            Color::from_hex(0xFBBF24)
        } else {
            Color::from_hex(0x64748B)
        },
        text_color: Color::from_hex(0xF8FAFC),
    });

    let andon_label = if snapshot.andon.halted {
        "CLEAR ANDON".to_string()
    } else {
        "ANDON!".to_string()
    };
    specs.push(BtnSpec {
        pref_w: pref_btn_w(&andon_label, s),
        label: andon_label,
        action: WorkbenchAction::ToggleAndon,
        bg: if snapshot.andon.halted {
            Color::rgba(22, 163, 74, 225)
        } else {
            Color::rgba(153, 27, 27, 225)
        },
        border: if snapshot.andon.halted {
            Color::from_hex(0x86EFAC)
        } else {
            Color::from_hex(0xF87171)
        },
        text_color: Color::from_hex(0xFEF2F2),
    });

    layout_button_row(
        out,
        tb[0] + pad_x,
        btn_y,
        (tb[2] - pad_x * 2.0).max(20.0),
        btn_h,
        6.0 * s,
        specs,
    );
}

fn build_andon_buttons(out: &mut Vec<OverlayButton>, andon: [f64; 4], s: f64) {
    let btn_w = (152.0 * s).min(andon[2] * 0.34).max(70.0);
    let btn_h = (30.0 * s).min(andon[3] - 12.0 * s).max(16.0);
    let btn_x = andon[0] + andon[2] - btn_w - 12.0 * s;
    let btn_y = andon[1] + (andon[3] - btn_h) * 0.5;
    out.push(OverlayButton {
        rect: [btn_x, btn_y, btn_w, btn_h],
        label: "CLEAR ANDON (!)".to_string(),
        action: WorkbenchAction::ToggleAndon,
        bg: Color::rgba(22, 101, 52, 238),
        border: Color::from_hex(0x86EFAC),
        text_color: Color::from_hex(0xF0FDF4),
    });
}

fn build_review_buttons(
    out: &mut Vec<OverlayButton>,
    rev: [f64; 4],
    s: f64,
    review_id: u64,
    show_diff: bool,
) {
    let pad = 12.0 * s;
    let btn_h = (26.0 * s).min(rev[3] * 0.28).max(16.0);
    let btn_y = rev[1] + rev[3] - btn_h - 8.0 * s;
    let mut specs = vec![
        BtnSpec {
            label: "[A] Approve".to_string(),
            pref_w: 112.0 * s,
            action: WorkbenchAction::ApproveReview(review_id),
            bg: Color::rgba(21, 128, 61, 225),
            border: Color::from_hex(0x4ADE80),
            text_color: Color::from_hex(0xF0FDF4),
        },
        BtnSpec {
            label: "[X] Reject".to_string(),
            pref_w: 102.0 * s,
            action: WorkbenchAction::RejectReview(review_id),
            bg: Color::rgba(153, 27, 27, 225),
            border: Color::from_hex(0xF87171),
            text_color: Color::from_hex(0xFEF2F2),
        },
    ];
    if show_diff {
        specs.push(BtnSpec {
            label: "[D] Diff".to_string(),
            pref_w: 88.0 * s,
            action: WorkbenchAction::ToggleDiffDrawer,
            bg: Color::rgba(146, 64, 14, 220),
            border: Color::from_hex(0xFBBF24),
            text_color: Color::from_hex(0xFEF3C7),
        });
    }
    layout_button_row(
        out,
        rev[0] + pad,
        btn_y,
        (rev[2] - pad * 2.0).max(40.0),
        btn_h,
        8.0 * s,
        specs,
    );
}

fn build_drawer_buttons(
    out: &mut Vec<OverlayButton>,
    dr: [f64; 4],
    s: f64,
    snapshot: &TautSnapshot,
    selected_node: Option<&str>,
    ui: &WorkbenchUiState,
) {
    let pad = 10.0 * s;
    // Close [X] button in top-right of drawer header
    let close_w = (26.0 * s).min(dr[2] * 0.14).max(18.0);
    let close_h = (22.0 * s).min(dr[3] * 0.24).max(14.0);
    out.push(OverlayButton {
        rect: [dr[0] + dr[2] - close_w - pad, dr[1] + 6.0 * s, close_w, close_h],
        label: "X".to_string(),
        action: WorkbenchAction::CloseDrawer,
        bg: Color::rgba(51, 65, 85, 220),
        border: Color::from_hex(0x94A3B8),
        text_color: Color::from_hex(0xF8FAFC),
    });

    match ui.active_drawer {
        ActiveDrawer::Diff => {
            let btn_h = (26.0 * s).min(dr[3] * 0.24).max(16.0);
            let btn_y = dr[1] + dr[3] - btn_h - 8.0 * s;
            let mut specs = Vec::new();
            if let Some(pending_reload) = snapshot
                .pending_reviews()
                .into_iter()
                .find(|r| r.kind == "reload")
            {
                specs.push(BtnSpec {
                    label: format!("Approve & Reload #{}", pending_reload.review_id),
                    pref_w: 176.0 * s,
                    action: WorkbenchAction::ApproveReview(pending_reload.review_id),
                    bg: Color::rgba(21, 128, 61, 225),
                    border: Color::from_hex(0x4ADE80),
                    text_color: Color::from_hex(0xF0FDF4),
                });
            } else if snapshot.diff_canvas_path.is_some() {
                specs.push(BtnSpec {
                    label: "Apply RELOAD".to_string(),
                    pref_w: 132.0 * s,
                    action: WorkbenchAction::ApplyReload,
                    bg: Color::rgba(21, 128, 61, 225),
                    border: Color::from_hex(0x4ADE80),
                    text_color: Color::from_hex(0xF0FDF4),
                });
            }
            specs.push(BtnSpec {
                label: "Undo Reload".to_string(),
                pref_w: 112.0 * s,
                action: WorkbenchAction::UndoReload,
                bg: Color::rgba(146, 64, 14, 220),
                border: Color::from_hex(0xF59E0B),
                text_color: Color::from_hex(0xFEF3C7),
            });
            specs.push(BtnSpec {
                label: "Refresh".to_string(),
                pref_w: 84.0 * s,
                action: WorkbenchAction::RefreshDiff,
                bg: Color::rgba(30, 41, 59, 230),
                border: Color::from_hex(0x38BDF8),
                text_color: Color::from_hex(0xE0F2FE),
            });
            layout_button_row(
                out,
                dr[0] + pad,
                btn_y,
                (dr[2] - pad * 2.0).max(40.0),
                btn_h,
                8.0 * s,
                specs,
            );
        }
        ActiveDrawer::Snapshots => {
            let Some(node_name) = selected_node else {
                return;
            };
            // Per-snapshot Restore buttons along right side of each visible row
            let list_top = dr[1] + 34.0 * s;
            let footer_h = (28.0 * s).min(dr[3] * 0.24).max(16.0);
            let footer_y = dr[1] + dr[3] - footer_h - 8.0 * s;
            let row_h = (26.0 * s).max(16.0);
            let restore_w = (82.0 * s).min(dr[2] * 0.26).max(48.0);

            if let Some(snaps) = snapshot.snapshots.get(node_name) {
                for (idx, snap) in snaps.iter().take(4).enumerate() {
                    let ry = list_top + (idx as f64) * (row_h + 4.0 * s);
                    if ry + row_h > footer_y - 4.0 * s {
                        break;
                    }
                    out.push(OverlayButton {
                        rect: [dr[0] + dr[2] - restore_w - pad, ry, restore_w, row_h],
                        label: "Restore".to_string(),
                        action: WorkbenchAction::RestoreSnapshot {
                            node: node_name.to_string(),
                            snap_id: snap.snap_id.clone(),
                        },
                        bg: Color::rgba(30, 64, 175, 220),
                        border: Color::from_hex(0x60A5FA),
                        text_color: Color::from_hex(0xEFF6FF),
                    });
                }
            }

            let has_tx = snapshot
                .status
                .nodes
                .iter()
                .find(|n| n.node == node_name)
                .and_then(|n| n.tx.as_ref())
                .is_some();
            let mut footer_specs = vec![BtnSpec {
                label: "+ New Snapshot".to_string(),
                pref_w: 132.0 * s,
                action: WorkbenchAction::TakeSnapshot(node_name.to_string()),
                bg: Color::rgba(15, 118, 110, 210),
                border: Color::from_hex(0x2DD4BF),
                text_color: Color::from_hex(0xF0FDFA),
            }];
            if has_tx {
                footer_specs.push(BtnSpec {
                    label: "TX Commit".to_string(),
                    pref_w: 102.0 * s,
                    action: WorkbenchAction::TxCommit(node_name.to_string()),
                    bg: Color::rgba(21, 128, 61, 220),
                    border: Color::from_hex(0x4ADE80),
                    text_color: Color::from_hex(0xF0FDF4),
                });
                footer_specs.push(BtnSpec {
                    label: "TX Rollback".to_string(),
                    pref_w: 112.0 * s,
                    action: WorkbenchAction::TxRollback(node_name.to_string()),
                    bg: Color::rgba(153, 27, 27, 220),
                    border: Color::from_hex(0xF87171),
                    text_color: Color::from_hex(0xFEF2F2),
                });
            } else {
                footer_specs.push(BtnSpec {
                    label: "TX Begin".to_string(),
                    pref_w: 94.0 * s,
                    action: WorkbenchAction::TxBegin(node_name.to_string()),
                    bg: Color::rgba(146, 64, 14, 215),
                    border: Color::from_hex(0xF59E0B),
                    text_color: Color::from_hex(0xFEF3C7),
                });
                footer_specs.push(BtnSpec {
                    label: "TX Subgraph".to_string(),
                    pref_w: 116.0 * s,
                    action: WorkbenchAction::TxBeginSubgraph(node_name.to_string()),
                    bg: Color::rgba(120, 53, 15, 210),
                    border: Color::from_hex(0xD97706),
                    text_color: Color::from_hex(0xFDE68A),
                });
            }
            layout_button_row(
                out,
                dr[0] + pad,
                footer_y,
                (dr[2] - pad * 2.0).max(40.0),
                footer_h,
                8.0 * s,
                footer_specs,
            );
        }
        ActiveDrawer::Ops => {
            let row_h = (24.0 * s).min(dr[3] * 0.16).max(15.0);
            let row_gap = 6.0 * s;
            let row1_y = dr[1] + 32.0 * s;
            let bottom_limit = dr[1] + dr[3] - 6.0 * s;

            // Row 1: RPC mode pills (`CALL`, `REACT`, `STEP`, `STEP dry`) + `Preset`
            if row1_y + row_h <= bottom_limit {
                let mut mode_specs = Vec::new();
                for m in [
                    OpsMode::Call,
                    OpsMode::React,
                    OpsMode::StepCommit,
                    OpsMode::StepDryRun,
                ] {
                    let active = ui.ops_mode == m;
                    mode_specs.push(BtnSpec {
                        pref_w: pref_btn_w(m.label(), s),
                        label: m.label().to_string(),
                        action: WorkbenchAction::SetOpsMode(m),
                        bg: if active {
                            Color::rgba(3, 105, 161, 235)
                        } else {
                            Color::rgba(30, 41, 59, 220)
                        },
                        border: if active {
                            Color::from_hex(0x38BDF8)
                        } else {
                            Color::from_hex(0x475569)
                        },
                        text_color: Color::from_hex(0xF8FAFC),
                    });
                }
                mode_specs.push(BtnSpec {
                    pref_w: pref_btn_w("Preset", s),
                    label: "Preset".to_string(),
                    action: WorkbenchAction::CycleOpsPreset,
                    bg: Color::rgba(49, 46, 129, 215),
                    border: Color::from_hex(0x818CF8),
                    text_color: Color::from_hex(0xE0E7FF),
                });
                layout_button_row(
                    out,
                    dr[0] + pad,
                    row1_y,
                    (dr[2] - pad * 2.0).max(40.0),
                    row_h,
                    6.0 * s,
                    mode_specs,
                );
            }

            // Row 2: Clickable Ops payload box + Run button
            let row2_y = row1_y + row_h + row_gap;
            if row2_y + row_h <= bottom_limit {
                let focused = ui.ops_focus == OpsInputFocus::OpsPayload;
                let run_label = format!("Run {}", ui.ops_mode.label());
                let run_w = pref_btn_w(&run_label, s).min(dr[2] * 0.30);
                let input_w = (dr[2] - pad * 2.0 - run_w - 6.0 * s).max(60.0);
                let payload_display = if focused {
                    format!("> {}_", ui.ops_payload)
                } else {
                    format!("> {}", ui.ops_payload)
                };
                out.push(OverlayButton {
                    rect: [dr[0] + pad, row2_y, input_w, row_h],
                    label: payload_display,
                    action: WorkbenchAction::FocusOpsPayload,
                    bg: Color::rgba(11, 17, 32, 240),
                    border: if focused {
                        Color::from_hex(0x38BDF8)
                    } else {
                        Color::from_hex(0x334155)
                    },
                    text_color: Color::from_hex(0xF8FAFC),
                });
                out.push(OverlayButton {
                    rect: [dr[0] + pad + input_w + 6.0 * s, row2_y, run_w, row_h],
                    label: run_label,
                    action: WorkbenchAction::ExecuteOps,
                    bg: Color::rgba(21, 128, 61, 230),
                    border: Color::from_hex(0x4ADE80),
                    text_color: Color::from_hex(0xF0FDF4),
                });
            }

            // Row 3: Live Micro Log search input + Severity toggle + Clear
            let row3_y = row2_y + row_h + row_gap;
            if row3_y + row_h <= bottom_limit {
                let focused = ui.ops_focus == OpsInputFocus::LogQuery;
                let sev_label = format!("Sev:{}", ui.log_filter.severity.short_label());
                let sev_w = pref_btn_w(&sev_label, s).min(dr[2] * 0.24);
                let clr_w = pref_btn_w("Clear", s).min(dr[2] * 0.18);
                let q_w = (dr[2] - pad * 2.0 - sev_w - clr_w - 12.0 * s).max(60.0);
                let q_display = if focused {
                    format!("log: {}_", ui.log_filter.query)
                } else if ui.log_filter.query.is_empty() {
                    "log filter... (G)".to_string()
                } else {
                    format!("log: {}", ui.log_filter.query)
                };
                out.push(OverlayButton {
                    rect: [dr[0] + pad, row3_y, q_w, row_h],
                    label: q_display,
                    action: WorkbenchAction::FocusLogQuery,
                    bg: Color::rgba(11, 17, 32, 240),
                    border: if focused {
                        Color::from_hex(0xFBBF24)
                    } else {
                        Color::from_hex(0x334155)
                    },
                    text_color: if ui.log_filter.query.is_empty() && !focused {
                        Color::from_hex(0x64748B)
                    } else {
                        Color::from_hex(0xFEF3C7)
                    },
                });
                out.push(OverlayButton {
                    rect: [dr[0] + pad + q_w + 6.0 * s, row3_y, sev_w, row_h],
                    label: sev_label,
                    action: WorkbenchAction::CycleLogSeverity,
                    bg: if ui.log_filter.is_active() {
                        Color::rgba(146, 64, 14, 225)
                    } else {
                        Color::rgba(30, 41, 59, 220)
                    },
                    border: Color::from_hex(0xFBBF24),
                    text_color: Color::from_hex(0xFEF3C7),
                });
                out.push(OverlayButton {
                    rect: [
                        dr[0] + pad + q_w + sev_w + 12.0 * s,
                        row3_y,
                        clr_w,
                        row_h,
                    ],
                    label: "Clear".to_string(),
                    action: WorkbenchAction::ClearLogFilter,
                    bg: Color::rgba(51, 65, 85, 220),
                    border: Color::from_hex(0x94A3B8),
                    text_color: Color::from_hex(0xF8FAFC),
                });
            }
        }
        ActiveDrawer::Faults | ActiveDrawer::None => {}
    }
}

/// Hit-test screen-pinned overlay buttons first, then card header `PIN`/`PINNED` pills in world space.
pub fn hit_test_workbench(
    screen_pt: [f64; 2],
    camera: &Camera2D,
    vp: Viewport,
    ui_scale: f64,
    workspace: &SpatialWorkspace,
    snapshot: &TautSnapshot,
    selected_node: Option<&str>,
    ui: &WorkbenchUiState,
) -> Option<WorkbenchAction> {
    let layout = compute_workbench_layout(vp, ui_scale, snapshot, selected_node, ui);
    for btn in &layout.buttons {
        if screen_rect_contains(btn.rect, screen_pt) {
            return Some(btn.action.clone());
        }
    }

    // Check clickable card ExtraBadge(0) ("PINNED" / "PIN +") in reverse z-order
    let world_pt = camera.screen_to_world(screen_pt, vp);
    for card in workspace.cards.iter().rev() {
        if let Some(solved) = card.last_solved() {
            if let Some(badge_rect) = solved.extra_badge_rect {
                if world_rect_contains(badge_rect, world_pt) {
                    return Some(WorkbenchAction::TogglePin(card.id.clone()));
                }
            }
        }
    }
    None
}

/// Returns `true` if `screen_pt` lies inside any screen-pinned overlay panel (so clicks on
/// drawer/toolbar backgrounds do not accidentally pan the canvas underneath).
pub fn point_hits_overlay_panel(
    screen_pt: [f64; 2],
    vp: Viewport,
    ui_scale: f64,
    snapshot: &TautSnapshot,
    selected_node: Option<&str>,
    ui: &WorkbenchUiState,
) -> bool {
    let layout = compute_workbench_layout(vp, ui_scale, snapshot, selected_node, ui);
    if screen_rect_contains(layout.hud, screen_pt)
        || screen_rect_contains(layout.toolbar, screen_pt)
    {
        return true;
    }
    if snapshot.andon.halted && screen_rect_contains(layout.andon, screen_pt) {
        return true;
    }
    if let Some(dr) = layout.drawer {
        if screen_rect_contains(dr, screen_pt) {
            return true;
        }
    }
    if !snapshot.pending_reviews().is_empty() && screen_rect_contains(layout.review, screen_pt) {
        return true;
    }
    if !snapshot.recent_events.is_empty() && screen_rect_contains(layout.watch, screen_pt) {
        return true;
    }
    false
}

/// Backwards-compatible wrapper emitting default overlays (no open drawer).
#[allow(clippy::too_many_arguments)]
pub fn emit_taut_overlays(
    scene: &mut Scene,
    workspace: &SpatialWorkspace,
    snapshot: &TautSnapshot,
    edges: &[EdgeMeta],
    camera: &Camera2D,
    vp: Viewport,
    time_secs: f32,
    ui_scale: f64,
) {
    let ui = WorkbenchUiState::default();
    let selected = workspace
        .selected_card
        .and_then(|i| workspace.cards.get(i))
        .map(|c| c.id.as_str());
    emit_taut_workbench(
        scene, workspace, snapshot, edges, camera, vp, time_secs, ui_scale, selected, &ui,
    );
}

/// Emit active pull pulse dots along Bezier edges plus HiDPI-scaled clickable workbench overlays.
#[allow(clippy::too_many_arguments)]
pub fn emit_taut_workbench(
    scene: &mut Scene,
    workspace: &SpatialWorkspace,
    snapshot: &TautSnapshot,
    edges: &[EdgeMeta],
    camera: &Camera2D,
    vp: Viewport,
    time_secs: f32,
    ui_scale: f64,
    selected_node: Option<&str>,
    ui: &WorkbenchUiState,
) {
    // 1. Animated pulse beads travelling along active capability-pull Bezier curves
    if !snapshot.andon.halted {
        for (i, edge) in edges.iter().enumerate() {
            if !edge.active {
                continue;
            }
            let (Some(src), Some(dst)) = (
                workspace.cards.get(edge.from_idx),
                workspace.cards.get(edge.to_idx),
            ) else {
                continue;
            };
            let p0 = [src.rect.x + src.rect.w, src.rect.y + src.rect.h * 0.5];
            let p3 = [dst.rect.x, dst.rect.y + dst.rect.h * 0.5];
            let dx = (p3[0] - p0[0]).abs().max(90.0) * 0.45;
            let p1 = [p0[0] + dx, p0[1]];
            let p2 = [p3[0] - dx, p3[1]];

            let phase = ((time_secs as f64 * 0.55) + (i as f64 * 0.31)).fract();
            let pt = eval_cubic(p0, p1, p2, p3, phase);
            scene.push_circle(
                pt,
                7.0,
                Color::from_hex(0xFEF08A),
                2.0,
                Color::from_hex(0xF59E0B),
            );
        }
    }

    let s = ui_scale.clamp(0.75, 3.5);
    let inv_z = 1.0 / camera.zoom;
    let layout = compute_workbench_layout(vp, s, snapshot, selected_node, ui);

    // 2. Top Workbench Toolbar shell
    let tb_rect = screen_to_world_rect(layout.toolbar, camera, vp);
    scene.push_rounded_rect(
        tb_rect,
        7.0 * s * inv_z,
        Color::rgba(15, 23, 42, 232),
        1.2 * s * inv_z,
        Color::from_hex(0x334155),
    );

    // 3. Red ANDON HALTED banner pinned below the toolbar
    if snapshot.andon.halted {
        let [ax, ay, aw, ah] = layout.andon;
        let banner_rect = screen_to_world_rect(layout.andon, camera, vp);
        scene.push_rounded_rect(
            banner_rect,
            8.0 * s * inv_z,
            Color::rgba(153, 27, 27, 242),
            2.0 * s * inv_z,
            Color::from_hex(0xF87171),
        );
        let line1 = format!(
            "ANDON HALTED | source: {} | reason: {}",
            if snapshot.andon.source.is_empty() {
                "operator"
            } else {
                &snapshot.andon.source
            },
            if snapshot.andon.reason.is_empty() {
                "line stopped"
            } else {
                &snapshot.andon.reason
            }
        );
        let frozen_list = if snapshot.andon.frozen_nodes.is_empty() {
            "none".to_string()
        } else {
            snapshot.andon.frozen_nodes.join(", ")
        };
        let line2 = format!("frozen: {frozen_list}");
        let text_max_w = (aw - 180.0 * s).max(120.0);
        let text_clip = screen_to_world_rect([ax, ay, text_max_w, ah], camera, vp);
        scene.push_clip(text_clip);
        scene.push_text(
            camera.screen_to_world([ax + 12.0 * s, ay + 8.0 * s], vp),
            line1,
            FontFamily::Mono,
            (16.0 * s).min(ah * 0.34) * inv_z,
            Color::from_hex(0xFEF2F2),
            None,
        );
        scene.push_text(
            camera.screen_to_world([ax + 12.0 * s, ay + ah * 0.54], vp),
            line2,
            FontFamily::Mono,
            (13.5 * s).min(ah * 0.28) * inv_z,
            Color::from_hex(0xFECACA),
            None,
        );
        scene.pop_clip();
    }

    // 4. Optional active workbench drawer (DIFF/RELOAD, SNAPSHOTS/TX, or FAULTS)
    if let Some(dr) = layout.drawer {
        emit_drawer_panel(scene, dr, s, inv_z, camera, vp, snapshot, selected_node, ui);
    }

    // 5. Bottom-right Kanban pending REVIEW card overlay
    let pending = snapshot.pending_reviews();
    if let Some(rev) = pending.first() {
        let [rx, ry, rw, _rh] = layout.review;
        let rect = screen_to_world_rect(layout.review, camera, vp);

        scene.push_rounded_rect(
            rect,
            10.0 * s * inv_z,
            Color::rgba(17, 24, 39, 242),
            2.0 * s * inv_z,
            Color::from_hex(0xF59E0B),
        );
        scene.push_clip(rect);
        let risk = rev.risk_level.as_deref().unwrap_or("normal");
        let hdr = format!(
            "REVIEW #{} ({}) · {} · {} open · by {}",
            rev.review_id,
            rev.kind,
            risk,
            pending.len(),
            rev.source
        );
        scene.push_text(
            camera.screen_to_world([rx + 12.0 * s, ry + 10.0 * s], vp),
            hdr,
            FontFamily::Mono,
            (14.0 * s).min(layout.review[3] * 0.14) * inv_z,
            Color::from_hex(0xFCD34D),
            None,
        );
        scene.push_text(
            camera.screen_to_world([rx + 12.0 * s, ry + 32.0 * s], vp),
            &rev.summary,
            FontFamily::Sans,
            (16.0 * s).min(layout.review[3] * 0.16) * inv_z,
            Color::from_hex(0xF8FAFC),
            Some((rw - 24.0 * s).max(80.0) * inv_z),
        );
        scene.pop_clip();
    }

    // 6. Bottom-left live WATCH event ticker (up to 3 most recent events)
    if !snapshot.recent_events.is_empty() {
        let [wx, wy, _ww, wh] = layout.watch;
        let rect = screen_to_world_rect(layout.watch, camera, vp);

        scene.push_rounded_rect(
            rect,
            8.0 * s * inv_z,
            Color::rgba(15, 23, 42, 232),
            1.4 * s * inv_z,
            Color::from_hex(0x334155),
        );
        scene.push_clip(rect);
        let watch_hdr = if ui.watch_dropped_total > 0 {
            format!("WATCH STREAM · storm coalesced (+{})", ui.watch_dropped_total)
        } else {
            "WATCH STREAM".to_string()
        };
        scene.push_text(
            camera.screen_to_world([wx + 12.0 * s, wy + 8.0 * s], vp),
            watch_hdr,
            FontFamily::Mono,
            (13.5 * s).min(wh * 0.17) * inv_z,
            if ui.watch_dropped_total > 0 {
                Color::from_hex(0xFBBF24)
            } else {
                Color::from_hex(0x38BDF8)
            },
            None,
        );
        let start = snapshot.recent_events.len().saturating_sub(3);
        let mut lines = String::new();
        for (i, ev) in snapshot.recent_events[start..].iter().enumerate() {
            if i > 0 {
                lines.push('\n');
            }
            lines.push_str(&ev.short_line());
        }
        scene.push_text(
            camera.screen_to_world([wx + 12.0 * s, wy + 28.0 * s], vp),
            lines,
            FontFamily::Mono,
            (14.0 * s).min(wh * 0.17) * inv_z,
            Color::from_hex(0xCBD5E1),
            None,
        );
        scene.pop_clip();
    }

    // 7. Render every clickable OverlayButton on top of its parent panel with hover feedback
    for btn in &layout.buttons {
        let hovered = ui.hovered_action.as_ref() == Some(&btn.action);
        let rect = screen_to_world_rect(btn.rect, camera, vp);
        let bg = if hovered {
            Color::rgba(
                btn.bg.r.saturating_add(30),
                btn.bg.g.saturating_add(30),
                btn.bg.b.saturating_add(30),
                250,
            )
        } else {
            btn.bg
        };
        let border = if hovered {
            Color::from_hex(0xFFFFFF)
        } else {
            btn.border
        };
        let border_w = if hovered { 1.8 } else { 1.1 } * s * inv_z;
        scene.push_rounded_rect(rect, 5.0 * s * inv_z, bg, border_w, border);
        scene.push_clip(rect);
        let font_px = (12.5 * s).min(btn.rect[3] * 0.58).max(8.5);
        let text_y = btn.rect[1] + ((btn.rect[3] - font_px) * 0.5).max(1.0);
        scene.push_text(
            camera.screen_to_world([btn.rect[0] + 6.0 * s, text_y], vp),
            &btn.label,
            FontFamily::Mono,
            font_px * inv_z,
            btn.text_color,
            None,
        );
        scene.pop_clip();
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_drawer_panel(
    scene: &mut Scene,
    dr: [f64; 4],
    s: f64,
    inv_z: f64,
    camera: &Camera2D,
    vp: Viewport,
    snapshot: &TautSnapshot,
    selected_node: Option<&str>,
    ui: &WorkbenchUiState,
) {
    let [dx, dy, dw, dh] = dr;
    let rect = screen_to_world_rect(dr, camera, vp);
    let border_col = match ui.active_drawer {
        ActiveDrawer::Diff => Color::from_hex(0xF59E0B),
        ActiveDrawer::Snapshots => Color::from_hex(0x2DD4BF),
        ActiveDrawer::Faults => Color::from_hex(0xEF4444),
        ActiveDrawer::Ops => Color::from_hex(0x38BDF8),
        ActiveDrawer::None => return,
    };
    scene.push_rounded_rect(
        rect,
        10.0 * s * inv_z,
        Color::rgba(15, 23, 42, 244),
        1.8 * s * inv_z,
        border_col,
    );
    scene.push_clip(rect);

    let hdr_px = (14.5 * s).min(dh * 0.14).max(10.0);
    let body_px = (13.0 * s).min(dh * 0.12).max(9.5);
    let pad = 12.0 * s;

    match ui.active_drawer {
        ActiveDrawer::Diff => {
            let src = snapshot
                .diff_source_label
                .as_deref()
                .unwrap_or("no active DIFF (pass --canvas <file>)");
            scene.push_text(
                camera.screen_to_world([dx + pad, dy + 8.0 * s], vp),
                format!("DIFF / RELOAD PREVIEW · {src}"),
                FontFamily::Mono,
                hdr_px * inv_z,
                Color::from_hex(0xFCD34D),
                None,
            );
            if let Some(diff) = &snapshot.active_diff {
                let risk_col = match diff.risk_level.as_str() {
                    "high" => Color::from_hex(0xF87171),
                    "warn" => Color::from_hex(0xFBBF24),
                    _ => Color::from_hex(0x4ADE80),
                };
                let summary = format!(
                    "+{} ~{} -{} (={} unchanged) | risk: {} | escalations: {}",
                    diff.added,
                    diff.updated,
                    diff.removed,
                    diff.unchanged,
                    diff.risk_level.to_uppercase(),
                    diff.escalations
                );
                scene.push_text(
                    camera.screen_to_world([dx + pad, dy + 28.0 * s], vp),
                    summary,
                    FontFamily::Mono,
                    body_px * inv_z,
                    risk_col,
                    None,
                );

                let mut y = dy + 48.0 * s;
                let max_y = dy + dh - 38.0 * s;
                for nd in &diff.nodes {
                    if y + body_px * 1.3 > max_y {
                        break;
                    }
                    let change_col = match nd.change.as_str() {
                        "added" => Color::from_hex(0x4ADE80),
                        "removed" => Color::from_hex(0xF87171),
                        _ => Color::from_hex(0x38BDF8),
                    };
                    let line = if nd.changes.is_empty() {
                        format!("[{}] {}", nd.change.to_uppercase(), nd.node)
                    } else {
                        format!("[{}] {}: {}", nd.change.to_uppercase(), nd.node, nd.changes)
                    };
                    scene.push_text(
                        camera.screen_to_world([dx + pad, y], vp),
                        line,
                        FontFamily::Mono,
                        body_px * inv_z,
                        change_col,
                        None,
                    );
                    y += body_px * 1.35;

                    for w in &nd.warnings {
                        if y + body_px * 1.2 > max_y {
                            break;
                        }
                        let w_col = if w.contains("[HIGH]") {
                            Color::from_hex(0xF87171)
                        } else {
                            Color::from_hex(0xFBBF24)
                        };
                        scene.push_text(
                            camera.screen_to_world([dx + pad + 10.0 * s, y], vp),
                            format!("! {w}"),
                            FontFamily::Mono,
                            (body_px * 0.92) * inv_z,
                            w_col,
                            None,
                        );
                        y += body_px * 1.28;
                    }
                    if !nd.permissions.is_empty() && y + body_px * 1.2 <= max_y {
                        let perm_px = body_px * 0.88;
                        let max_chars = ((dw - pad * 2.0 - 14.0 * s) / (perm_px * 0.62))
                            .floor()
                            .max(18.0) as usize;
                        let perm_line = truncate_ellipsis(&format!("perm: {}", nd.permissions), max_chars);
                        scene.push_text(
                            camera.screen_to_world([dx + pad + 10.0 * s, y], vp),
                            perm_line,
                            FontFamily::Mono,
                            perm_px * inv_z,
                            Color::from_hex(0x94A3B8),
                            None,
                        );
                        y += body_px * 1.25;
                    }
                }
            } else {
                scene.push_text(
                    camera.screen_to_world([dx + pad, dy + 34.0 * s], vp),
                    "No pending reload diff. Launch with --canvas <path> or propose a reload.",
                    FontFamily::Sans,
                    body_px * inv_z,
                    Color::from_hex(0x94A3B8),
                    Some((dw - pad * 2.0) * inv_z),
                );
            }
        }
        ActiveDrawer::Snapshots => {
            let node_name = selected_node.unwrap_or("(none)");
            let tx_tag = selected_node
                .and_then(|n| snapshot.status.nodes.iter().find(|s| s.node == n))
                .and_then(|s| s.tx.as_deref())
                .map(|t| format!(" · ACTIVE TX: {t}"))
                .unwrap_or_default();
            scene.push_text(
                camera.screen_to_world([dx + pad, dy + 8.0 * s], vp),
                format!("SNAPSHOTS & TX · {node_name}{tx_tag}"),
                FontFamily::Mono,
                hdr_px * inv_z,
                Color::from_hex(0x5EEAD4),
                None,
            );
            let list_top = dy + 34.0 * s;
            let footer_h = (28.0 * s).min(dh * 0.24).max(16.0);
            let footer_y = dy + dh - footer_h - 8.0 * s;
            let row_h = (26.0 * s).max(16.0);

            if let Some(snaps) = selected_node.and_then(|n| snapshot.snapshots.get(n)) {
                if snaps.is_empty() {
                    scene.push_text(
                        camera.screen_to_world([dx + pad, list_top + 4.0 * s], vp),
                        "No snapshots yet. Click '+ New Snapshot' to take a freeze-consistent cut.",
                        FontFamily::Sans,
                        body_px * inv_z,
                        Color::from_hex(0x94A3B8),
                        Some((dw - pad * 2.0) * inv_z),
                    );
                } else {
                    for (idx, snap) in snaps.iter().take(4).enumerate() {
                        let ry = list_top + (idx as f64) * (row_h + 4.0 * s);
                        if ry + row_h > footer_y - 4.0 * s {
                            break;
                        }
                        let row_rect = screen_to_world_rect(
                            [dx + pad, ry, (dw - pad * 2.0 - 90.0 * s).max(80.0), row_h],
                            camera,
                            vp,
                        );
                        scene.push_rounded_rect(
                            row_rect,
                            4.0 * s * inv_z,
                            Color::rgba(30, 41, 59, 180),
                            1.0 * s * inv_z,
                            Color::from_hex(0x334155),
                        );
                        let kb = snap.bytes as f64 / 1024.0;
                        let line = format!(
                            "{} · {} · {} files · {:.1} KB",
                            snap.snap_id, snap.label, snap.files, kb
                        );
                        scene.push_text(
                            camera.screen_to_world([dx + pad + 8.0 * s, ry + (row_h - body_px) * 0.5], vp),
                            line,
                            FontFamily::Mono,
                            body_px * inv_z,
                            Color::from_hex(0xE2E8F0),
                            None,
                        );
                    }
                }
            }
        }
        ActiveDrawer::Faults => {
            scene.push_text(
                camera.screen_to_world([dx + pad, dy + 8.0 * s], vp),
                format!("FAULTS LEDGER · {} recorded", snapshot.faults.len()),
                FontFamily::Mono,
                hdr_px * inv_z,
                Color::from_hex(0xFCA5A5),
                None,
            );
            if snapshot.faults.is_empty() {
                scene.push_text(
                    camera.screen_to_world([dx + pad, dy + 36.0 * s], vp),
                    "0 faults recorded — all supervised nodes healthy.",
                    FontFamily::Sans,
                    body_px * inv_z,
                    Color::from_hex(0x86EFAC),
                    None,
                );
            } else {
                let mut y = dy + 34.0 * s;
                let max_y = dy + dh - 10.0 * s;
                for fault in snapshot.faults.iter().rev().take(4) {
                    if y + body_px * 1.4 > max_y {
                        break;
                    }
                    scene.push_text(
                        camera.screen_to_world([dx + pad, y], vp),
                        format!("#{} [{}/{}] {}", fault.seq, fault.source, fault.kind, fault.message),
                        FontFamily::Mono,
                        body_px * inv_z,
                        Color::from_hex(0xFECACA),
                        None,
                    );
                    y += body_px * 1.38;
                    if let Some(tail) = fault.stderr_tail.last() {
                        if y + body_px * 1.2 <= max_y {
                            scene.push_text(
                                camera.screen_to_world([dx + pad + 10.0 * s, y], vp),
                                format!("stderr: {tail}"),
                                FontFamily::Mono,
                                (body_px * 0.9) * inv_z,
                                Color::from_hex(0x94A3B8),
                                None,
                            );
                            y += body_px * 1.3;
                        }
                    }
                }
            }
        }
        ActiveDrawer::Ops => {
            let node_name = selected_node.unwrap_or("(none)");
            scene.push_text(
                camera.screen_to_world([dx + pad, dy + 8.0 * s], vp),
                format!("OPS RPC & LOG SEARCH · target: {node_name}"),
                FontFamily::Mono,
                hdr_px * inv_z,
                Color::from_hex(0x7DD3FC),
                None,
            );

            // Output console below the 3 interactive control rows
            let row_h = (24.0 * s).min(dh * 0.16).max(15.0);
            let row_gap = 6.0 * s;
            let console_y = dy + 32.0 * s + 3.0 * (row_h + row_gap) + 2.0 * s;
            let console_h = (dy + dh - console_y - 8.0 * s).max(0.0);
            if console_h >= 24.0 {
                let console_rect = screen_to_world_rect(
                    [dx + pad, console_y, (dw - pad * 2.0).max(60.0), console_h],
                    camera,
                    vp,
                );
                scene.push_rounded_rect(
                    console_rect,
                    6.0 * s * inv_z,
                    Color::from_hex(0x0B1120),
                    1.0 * s * inv_z,
                    if ui.ops_last_ok {
                        Color::from_hex(0x1E293B)
                    } else {
                        Color::from_hex(0xF87171)
                    },
                );
                scene.push_clip(console_rect);
                let line_px = (11.5 * s).min(console_h * 0.28).max(8.5);
                let mut y = console_y + 6.0 * s;
                let max_y = console_y + console_h - 4.0 * s;
                if let Some(ref cmd_str) = ui.ops_last_command {
                    scene.push_text(
                        camera.screen_to_world([dx + pad + 8.0 * s, y], vp),
                        format!("$ {cmd_str}"),
                        FontFamily::Mono,
                        line_px * inv_z,
                        Color::from_hex(0x38BDF8),
                        None,
                    );
                    y += line_px * 1.32;
                }
                if ui.ops_last_reply.is_empty() {
                    if y + line_px <= max_y {
                        scene.push_text(
                            camera.screen_to_world([dx + pad + 8.0 * s, y], vp),
                            "Click 'Run' or press Enter to invoke CALL / REACT / STEP on target node.",
                            FontFamily::Sans,
                            line_px * inv_z,
                            Color::from_hex(0x64748B),
                            None,
                        );
                    }
                } else {
                    let reply_col = if ui.ops_last_ok {
                        Color::from_hex(0x86EFAC)
                    } else {
                        Color::from_hex(0xFCA5A5)
                    };
                    let max_chars = (((dw - pad * 2.0 - 16.0 * s) / (line_px * 0.62)).floor().max(18.0)) as usize;
                    for line in ui.ops_last_reply.iter().take(5) {
                        if y + line_px > max_y {
                            break;
                        }
                        scene.push_text(
                            camera.screen_to_world([dx + pad + 8.0 * s, y], vp),
                            truncate_ellipsis(line, max_chars),
                            FontFamily::Mono,
                            line_px * inv_z,
                            reply_col,
                            None,
                        );
                        y += line_px * 1.28;
                    }
                }
                scene.pop_clip();
            }
        }
        ActiveDrawer::None => {}
    }

    scene.pop_clip();
}

#[inline]
fn screen_to_world_rect(r: [f64; 4], camera: &Camera2D, vp: Viewport) -> WorldRect {
    let tl = camera.screen_to_world([r[0], r[1]], vp);
    let inv_z = 1.0 / camera.zoom;
    WorldRect::new(tl[0], tl[1], r[2] * inv_z, r[3] * inv_z)
}

#[inline]
fn screen_rect_contains(r: [f64; 4], pt: [f64; 2]) -> bool {
    pt[0] >= r[0] && pt[0] <= r[0] + r[2] && pt[1] >= r[1] && pt[1] <= r[1] + r[3]
}

#[inline]
fn world_rect_contains(r: WorldRect, pt: [f64; 2]) -> bool {
    pt[0] >= r.x && pt[0] <= r.x + r.w && pt[1] >= r.y && pt[1] <= r.y + r.h
}

fn truncate_ellipsis(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let mut out: String = s.chars().take(keep).collect();
    out.push_str("...");
    out
}
