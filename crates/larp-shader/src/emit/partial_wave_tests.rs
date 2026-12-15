// Adapted from larpcity/larp PR #5459 & #5857 and vodka 0.7.3
// (`crates/larp-shader/src/emit/partial_wave_tests.rs`, GPL-3.0).
//! Regression tests for a masked binary16 wave sum on 64-lane and 32-lane hosts.

use super::{HostShader, lower};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{ShaderError, io, ir, resource, structure};

const S_ENDPGM: u32 = 0xBF81_0000;

/// SOP1 `s_mov_b32 sdst, src0`.
const fn s_mov_b32(sdst: u32, src0: u32) -> u32 {
    0xBE80_0000 | sdst << 16 | 0x03 << 8 | src0
}

/// SOPP `s_cbranch_execz`, `skip` dwords ahead of the next instruction.
const fn s_cbranch_execz(skip: u32) -> u32 {
    0xBF88_0000 | skip
}

/// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], 0`.
const fn s_load_dwordx4(dst: u32, base: u32) -> [u32; 2] {
    [0x3D << 26 | 0x02 << 18 | dst << 6 | base >> 1, 125 << 25]
}

/// VOP1 `op vdst, src0` (`src0`: 0..105 an SGPR, 256.. a VGPR).
const fn vop1(op: u32, vdst: u32, src0: u32) -> u32 {
    0x7E00_0000 | vdst << 17 | op << 9 | src0
}

/// VOPC `op vcc (or exec, for v_cmpx), s<s0>, v<v1>`.
const fn vopc(op: u32, s0: u32, v1: u32) -> u32 {
    0x7C00_0000 | op << 17 | v1 << 9 | s0
}

/// MUBUF `buffer_store_dword v<vdata>, off, s[srsrc:srsrc+3], 0`.
const fn buffer_store_dword(vdata: u32, srsrc: u32) -> [u32; 2] {
    [
        0x38 << 26 | 0x1C << 18,
        0x80 << 24 | (srsrc >> 2 & 0x1F) << 16 | vdata << 8,
    ]
}

/// `v_cmpx_gt_u32 s0, v0`: lanes whose thread index is below root constant `s0`
/// continue; the remaining lanes are inactive (a dispatch bound check).
const BOUND: u32 = vopc(0xD4, 0, 0);

/// Console wave64 binary16 wave sum (`v7`'s low half, +0 outside EXEC via
/// `s_or_saveexec_b64` + `v_cndmask_b32`, four DPP additions, `v_permlanex16_b32`,
/// 32-lane half exchange through `v_readlane_b32` into `s7`, and EXEC restore).
const TITLE_HALF_SUM: [u32; 20] = [
    0xBE84_25C1,
    0xD501_0001,
    0x0012_0E80,
    0x6402_02E9,
    0xDE54_C101,
    0x6402_02E9,
    0x9360_1201,
    0x6402_02E9,
    0x0009_2401,
    0x6402_02FA,
    0xFF09_4001,
    0xD778_0002,
    0x0201_0101,
    0x6402_0302,
    0xD760_0007,
    0x0001_4101,
    0x6402_0207,
    0xD760_0007,
    0x0001_0101,
    0xBEFE_0404,
];

/// Translates a console wave64 compute program in a 64-thread group through
/// [`super::emit`] for either a 64-lane host (`wave32 = false`) or 32-lane
/// host (`wave32 = true`).
fn translated(body: &[u32], wave32: bool) -> Result<HostShader, ShaderError> {
    let mut words = vec![s_mov_b32(5, 0x80)];
    words.extend_from_slice(&s_load_dwordx4(8, 4));
    words.extend_from_slice(body);
    words.extend_from_slice(&buffer_store_dword(1, 8));
    words.push(S_ENDPGM);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [64, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let was = lower::TEST_HOST_WAVE32.replace(Some(wave32));
    let r = (|| {
        let p = ir::build(&native.code, native.wave64, native.vgprs)?;
        let st = structure::structure(&p)?;
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
        let io = io::raise(&p, &native)?;
        let c = crate::dxbc::Container {
            digest: [0; 16],
            version: (0, 0),
            size: 0,
            parts: Vec::new(),
            raw: &[],
        };
        super::emit(&c, &native, &p, &st, &io, &res)
    })();
    lower::TEST_HOST_WAVE32.set(was);
    r
}

/// The DXIL operations (`dx.op.*`) a translation calls.
fn ops(dxil: &[u8]) -> Vec<String> {
    let mut names: Vec<String> = lower::int_image_load_tests::dxil_names(dxil)
        .into_iter()
        .filter(|n| n.starts_with("dx.op."))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Model of the console's balanced binary tree (`wave::buddies`) over 64 terms
/// (inactive lanes outside `here` contribute `+0.0`) versus the `first_of`
/// ballot lowering: each active lane adds, step by step, the partial sum of the
/// first active lane in its partner's `2^step` run (or `+0.0` if empty).
#[test]
fn a_sum_read_from_the_first_lane_here_of_each_run_is_the_console_tree() {
    let add = |a: f32, b: f32| a + b;
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..2000 {
        let here: u64 = match round {
            0 => u64::MAX,
            1 => 1,
            2 => 1 << 63,
            3 => 0xFFFF_FFFF_0000_0000,
            _ => next() & next() | 1 << (next() % 64),
        };
        let terms: Vec<f32> = (0..64)
            .map(|_| (next() % 2_000_001) as f32 / 977.0 - 1000.0)
            .collect();
        let term = |l: usize| if here >> l & 1 != 0 { terms[l] } else { 0.0 };
        let mut level: Vec<f32> = (0..64).map(term).collect();
        while level.len() > 1 {
            level = level.chunks(2).map(|p| add(p[0], p[1])).collect();
        }
        let console = level[0];
        let mut sum: Vec<f32> = (0..64).map(term).collect();
        for step in 0..6 {
            let before = sum.clone();
            for lane in (0..64).filter(|&l| here >> l & 1 != 0) {
                let base = (lane ^ 1 << step) & !((1 << step) - 1);
                let run = here >> base & ((1u64 << (1 << step)) - 1);
                let theirs = if run == 0 {
                    0.0
                } else {
                    before[base + run.trailing_zeros() as usize]
                };
                sum[lane] = add(before[lane], theirs);
            }
        }
        for lane in (0..64).filter(|&l| here >> l & 1 != 0) {
            assert_eq!(
                sum[lane].to_bits(),
                console.to_bits(),
                "lanes {here:#x}, lane {lane}"
            );
        }
    }
}

/// Where every lane runs, the 16-bit wave sum uses the plain butterfly of lane
/// reads; behind a bound check (`v_cmpx_gt_u32` + `s_cbranch_execz`) on a
/// 64-lane host it translates directly via `waveActiveBallot` + `unaryBits`.
#[test]
fn a_16_bit_wave_sum_where_not_every_lane_runs_translates_on_a_64_lane_host() {
    let mut every = vec![vop1(0x01, 7, 256)]; // v_mov_b32 v7, v0
    every.extend_from_slice(&TITLE_HALF_SUM);
    every.push(vop1(0x01, 1, 7)); // v_mov_b32 v1, s7
    let every = translated(&every, false).expect("every lane runs");
    let every = ops(&every.dxil);
    assert!(
        every.iter().any(|o| o.starts_with("dx.op.waveReadLaneAt")),
        "{every:?}"
    );
    assert!(
        !every.iter().any(|o| o.starts_with("dx.op.waveActiveBallot")),
        "{every:?}"
    );

    let mut bounded = vec![
        vop1(0x01, 7, 256),
        BOUND,
        s_cbranch_execz(TITLE_HALF_SUM.len() as u32 + 1),
    ];
    bounded.extend_from_slice(&TITLE_HALF_SUM);
    bounded.push(vop1(0x01, 1, 7)); // v_mov_b32 v1, s7
    let bounded = translated(&bounded, false).expect("behind the bound check on wave64");
    let bounded = ops(&bounded.dxil);
    assert!(
        bounded.iter().any(|o| o.starts_with("dx.op.waveActiveBallot")),
        "{bounded:?}"
    );
    assert!(
        bounded.iter().any(|o| o.starts_with("dx.op.waveReadLaneAt")),
        "{bounded:?}"
    );
    assert!(
        bounded.iter().any(|o| o.starts_with("dx.op.unaryBits")),
        "{bounded:?}"
    );
}

/// On a 32-lane host (NVIDIA), the 16-bit wave sum still takes the two-half
/// exchange path without emitting `waveActiveBallot` or `unaryBits`.
#[test]
fn a_16_bit_wave_sum_on_a_32_lane_host_keeps_the_half_exchange_path() {
    let mut bounded = vec![
        vop1(0x01, 7, 256),
        BOUND,
        s_cbranch_execz(TITLE_HALF_SUM.len() as u32 + 1),
    ];
    bounded.extend_from_slice(&TITLE_HALF_SUM);
    bounded.push(vop1(0x01, 1, 7)); // v_mov_b32 v1, s7
    let bounded = translated(&bounded, true).expect("behind the bound check on wave32");
    let bounded = ops(&bounded.dxil);
    assert!(
        bounded.iter().any(|o| o.starts_with("dx.op.waveReadLaneAt")),
        "{bounded:?}"
    );
    assert!(
        !bounded.iter().any(|o| o.starts_with("dx.op.waveActiveBallot")),
        "{bounded:?}"
    );
    assert!(
        !bounded.iter().any(|o| o.starts_with("dx.op.unaryBits")),
        "{bounded:?}"
    );
}
