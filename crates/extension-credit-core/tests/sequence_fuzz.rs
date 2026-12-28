use extension_credit_core::{
    can_sweep_surplus_on_close, classify_delivery, effective_rent_floor, is_default_mature,
    outstanding_lamports, plan_close_advance, plan_mark_default, plan_open_advance, plan_recoup,
    plan_sweep_closed_advance, CoreAdvanceState, CreditabilityDisposition,
    ExtensionCreditCoreError, MIN_ADVANCE_LAMPORTS, MIN_EXTENSION_BOND_LAMPORTS,
};

const RENT_FLOOR: u64 = 1_551_600;

#[test]
#[allow(clippy::arithmetic_side_effects)]
fn isa_chain_gap_4_stateful_advance_lifecycle_sequence_fuzzer() {
    // Deterministic SplitMix64 PRNG (zero new crate deps, --locked safe).
    struct Rng(u64);
    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn range_u64(&mut self, lo: u64, hi_excl: u64) -> u64 {
            lo + (self.next_u64() % (hi_excl - lo))
        }
        fn coin(&mut self) -> bool {
            (self.next_u64() & 1) == 1
        }
    }

    const ZERO_BYTE_RENT: u64 = 890_880;
    let mut rng = Rng(0x15a_e0c0_0004_u64);

    // Run 200 multi-cycle lifecycles x 32 steps = 6,400+ state transitions.
    for _cycle in 0..200 {
        let mut now = 1_765_000_000i64;
        let mut pda_open = false;
        let mut state: Option<CoreAdvanceState> = None;
        let mut pinned_rent: u64 = 0;
        let mut live_rent: u64 = RENT_FLOOR;
        let mut vault_balance: u64 = 0;
        let mut backer_balance: u64 = 0;
        let mut recipient_balance: u64 = 0;
        let mut fallback_balance: u64 = 0;
        let mut total_injected: u128 = 0;

        let recipient_exec = rng.range_u64(0, 5) == 0;
        let recipient_empty_sys = !recipient_exec && rng.coin();
        if !recipient_empty_sys && !recipient_exec {
            // Funded normal wallet
            recipient_balance = ZERO_BYTE_RENT;
            total_injected += u128::from(ZERO_BYTE_RENT);
        }

        // Seed occasional pre-existing late-payout dust on closed PDA before first open.
        let pre_dust = if rng.coin() {
            rng.range_u64(1, 2_000_000)
        } else {
            0
        };
        vault_balance += pre_dust;
        total_injected += u128::from(pre_dust);

        for _step in 0..32 {
            now += rng.range_u64(0, 120_000) as i64;
            let act = rng.range_u64(0, 8);

            match act {
                0 => {
                    // open_advance (with any pre-existing dust on the closed PDA)
                    let principal = if rng.range_u64(0, 8) == 0 {
                        rng.range_u64(0, MIN_ADVANCE_LAMPORTS) // should reject AdvanceTooLow
                    } else {
                        rng.range_u64(MIN_ADVANCE_LAMPORTS, 15_000_001)
                    };
                    let is_self = rng.range_u64(0, 10) == 0;
                    let is_unbonding = rng.range_u64(0, 10) == 0;
                    let bond = if rng.range_u64(0, 10) == 0 {
                        MIN_EXTENSION_BOND_LAMPORTS - 1
                    } else {
                        MIN_EXTENSION_BOND_LAMPORTS
                    };
                    let res = plan_open_advance(
                        principal,
                        vault_balance,
                        live_rent,
                        is_self,
                        !pda_open,
                        true,
                        true,
                        is_unbonding,
                        bond,
                        MIN_EXTENSION_BOND_LAMPORTS,
                        now,
                    );
                    if pda_open {
                        // Never allow opening over an already-active Advance PDA
                        assert!(res.is_err());
                    } else if let Ok(plan) = res {
                        // Backer injects advance + rent into the system; pre_existing drains to recipient/fallback
                        total_injected += u128::from(plan.flows.backer_to_recipient)
                            + u128::from(plan.flows.backer_to_advance_rent);
                        assert_eq!(plan.flows.pre_existing_to_recipient, vault_balance);
                        let pre_out = plan.flows.pre_existing_to_recipient;
                        vault_balance -= pre_out;
                        if recipient_exec {
                            fallback_balance += pre_out + plan.flows.backer_to_recipient;
                        } else {
                            recipient_balance += pre_out + plan.flows.backer_to_recipient;
                        }
                        vault_balance += plan.flows.backer_to_advance_rent;
                        pinned_rent = live_rent;
                        state = Some(plan.next_state);
                        pda_open = true;
                        assert_eq!(vault_balance, pinned_rent);
                    }
                }
                1 | 2 => {
                    // External earnings routed to the Advance PDA (both while open & while closed,
                    // including sub-rent 1-lamport dust and large payouts!).
                    let incoming = match rng.range_u64(0, 4) {
                        0 => rng.range_u64(1, 500),                    // tiny dust
                        1 => rng.range_u64(1, ZERO_BYTE_RENT),         // sub-rent
                        2 => rng.range_u64(ZERO_BYTE_RENT, 5_000_000), // medium
                        _ => rng.range_u64(5_000_000, 20_000_000),     // large
                    };
                    vault_balance += incoming;
                    total_injected += u128::from(incoming);
                }
                3 => {
                    // Simulate SIMD-0194 downward rent drop OR upward rent hike.
                    live_rent = match rng.range_u64(0, 3) {
                        0 => 621_000,    // SIMD-0194 drop below pinned
                        1 => RENT_FLOOR, // baseline
                        _ => 2_500_000,  // rent hike above pinned
                    };
                }
                4 | 5 => {
                    // route_and_recoup with effective_rent_floor = max(pinned, live)
                    // and classify_delivery handling Direct / RetainSubRentDust / RedirectToFallback!
                    if let Some(st) = state {
                        let floor = effective_rent_floor(pinned_rent, live_rent);
                        assert_eq!(floor, pinned_rent.max(live_rent));
                        if !pda_open {
                            assert_eq!(
                                plan_recoup(st, vault_balance, floor),
                                Err(ExtensionCreditCoreError::InvalidLamportSource)
                            );
                        } else {
                            let bal_before = vault_balance;
                            let plan = plan_recoup(st, vault_balance, floor).unwrap();
                            assert_eq!(
                                u128::from(plan.to_backer)
                                    + u128::from(plan.to_recipient)
                                    + u128::from(plan.remaining_balance),
                                u128::from(bal_before)
                            );
                            assert!(plan.new_recouped <= st.principal_lamports);
                            assert!(plan.new_recouped >= st.recouped_lamports);
                            if bal_before >= floor {
                                assert_eq!(plan.remaining_balance, floor);
                            }
                            // SIMD-0194 safety: downward rent drop can NEVER forge recoupment!
                            if bal_before == pinned_rent && live_rent < pinned_rent {
                                assert_eq!(plan.to_backer, 0);
                                assert_eq!(plan.to_recipient, 0);
                                assert_eq!(plan.new_recouped, st.recouped_lamports);
                            }

                            // Apply backer leg (always creditable in model)
                            vault_balance -= plan.to_backer;
                            backer_balance += plan.to_backer;

                            // Classify recipient delivery leg (F-P0-04)
                            let disp = classify_delivery(
                                plan.to_recipient,
                                recipient_exec,
                                recipient_empty_sys,
                                recipient_balance,
                                ZERO_BYTE_RENT,
                            );
                            match disp {
                                CreditabilityDisposition::Direct => {
                                    vault_balance -= plan.to_recipient;
                                    recipient_balance += plan.to_recipient;
                                }
                                CreditabilityDisposition::RedirectToFallback => {
                                    vault_balance -= plan.to_recipient;
                                    fallback_balance += plan.to_recipient;
                                }
                                CreditabilityDisposition::RetainSubRentDust => {
                                    // Retained in vault until topped up or swept on close!
                                }
                            }
                            state = Some(plan.next_state);
                        }
                    }
                }
                6 => {
                    // close_advance (including dust/executable surplus sweep check)
                    if let Some(st) = state {
                        let floor = effective_rent_floor(pinned_rent, live_rent);
                        if !pda_open {
                            assert_eq!(
                                plan_close_advance(st, vault_balance, floor, true),
                                Err(ExtensionCreditCoreError::InvalidLamportSource)
                            );
                        } else {
                            let surplus = vault_balance.saturating_sub(floor);
                            if surplus > 0
                                && outstanding_lamports(st).unwrap() == 0
                                && can_sweep_surplus_on_close(
                                    surplus,
                                    recipient_exec,
                                    recipient_empty_sys,
                                    recipient_balance,
                                    ZERO_BYTE_RENT,
                                )
                            {
                                // Uncreditable residual dust swept to fallback before closing
                                vault_balance -= surplus;
                                fallback_balance += surplus;
                            }
                            if let Ok(closed) = plan_close_advance(st, vault_balance, floor, true) {
                                assert_eq!(closed.rent_to_backer, vault_balance);
                                backer_balance += closed.rent_to_backer;
                                vault_balance = 0;
                                state = Some(closed.next_state);
                                pda_open = false;
                            }
                        }
                    }
                }
                _ => {
                    // mark_default (when open and mature) OR sweep_closed_advance (when closed)
                    if pda_open {
                        if let Some(st) = state {
                            let floor = effective_rent_floor(pinned_rent, live_rent);
                            let mature = is_default_mature(st.opened_at, now).unwrap();
                            if mature {
                                if let Ok(def) =
                                    plan_mark_default(st, vault_balance, floor, true, true)
                                {
                                    assert_eq!(def.to_recipient, 0);
                                    assert!(def.new_recouped < st.principal_lamports);
                                    assert_eq!(
                                        u128::from(def.to_backer) + u128::from(def.rent_to_backer),
                                        u128::from(vault_balance)
                                    );
                                    backer_balance += def.to_backer + def.rent_to_backer;
                                    vault_balance = 0;
                                    state = Some(def.next_state);
                                    pda_open = false;
                                }
                            }
                        }
                    } else {
                        let sweep = plan_sweep_closed_advance(true, vault_balance).unwrap();
                        assert_eq!(sweep.to_recipient, vault_balance);
                        assert_eq!(sweep.remaining_balance, 0);
                        vault_balance = 0;
                        if recipient_exec {
                            fallback_balance += sweep.to_recipient;
                        } else {
                            recipient_balance += sweep.to_recipient;
                        }
                    }
                }
            }

            // Core invariants checked after EVERY step:
            // 1. Exact lamport conservation across vault + backer + recipient + fallback!
            let live_total = u128::from(vault_balance)
                + u128::from(backer_balance)
                + u128::from(recipient_balance)
                + u128::from(fallback_balance);
            assert_eq!(
                live_total, total_injected,
                "lamport conservation violated on cycle {_cycle}, step {_step}"
            );
            // 2. recouped <= principal always!
            if let Some(st) = state {
                assert!(st.recouped_lamports <= st.principal_lamports);
            }
        }

        // Any lamports left on a closed PDA at the end MUST be 100% recoverable via sweep_closed_advance.
        if !pda_open && vault_balance > 0 {
            let sweep = plan_sweep_closed_advance(true, vault_balance).unwrap();
            assert_eq!(sweep.to_recipient, vault_balance);
            assert_eq!(sweep.remaining_balance, 0);
        }
    }
}
