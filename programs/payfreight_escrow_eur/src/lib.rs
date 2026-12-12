//! PayFreight EURC escrow – 45-minute dual funding window.
//! Development contract: requires audited policy, tests, deployment and backend integration.
//! Shipper deposits freight + 250 EURC; carrier deposits 250 EURC.
//! Incomplete funding refunds 100%; completed delivery returns both deposits.
//! Devnet only: cancellation fault is verified by admin; timeout settlement requires a keeper.
//! Exact EURC mint allowlist and deployed program ID are required before real funds.
use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount, Transfer};

#[cfg(not(feature = "mainnet"))]
declare_id!("FsXVVrRd2M7v1ATRuihyCGZTAThz6gHxdQWQtgGrt3BQ");

#[cfg(feature = "mainnet")]
declare_id!("5tPzYiUvQYe6dBsLmxkquHjE5psjVo1dMNqzrwmxPdn4"); // REPLACE with deployed program ID
use anchor_lang::solana_program::pubkey;

#[cfg(not(feature = "mainnet"))]
const PAYFREIGHT_ADMIN: Pubkey =
    pubkey!("8mJZXu7RnTKem7xMAwmorZ247cwrq1AteynBGLg1gDcX");

#[cfg(feature = "mainnet")]
const PAYFREIGHT_ADMIN: Pubkey =
    pubkey!("81fncVsvwJgvXrLwdmX2B2awFsea7mNVd6CNiKPjEBmq");
const PAYFREIGHT_TREASURY: Pubkey =
    pubkey!("D6SsbsM2qdd9sdojwi9e7vzRmHYw7RfuoxWJDBB7yiPN");

const PAYFREIGHT_RESERVE: Pubkey =
    pubkey!("D9U6F6jnVSf9dqiRbTZsNiafEftx895BeQhtrcDp6vej");
const EURC_MINT: Pubkey = pubkey!("HzwqbKZw8HxMN6bF2yFZNrht3c2iXXzpKcFu7uBEDKtr");
const WINDOW_SECONDS: i64 = 45 * 60;
const CANCELLATION_RESPONSE_SECONDS: i64 = 24 * 60 * 60;
const SHIPPER_DEPOSIT: u64 = 250_000_000;
const CARRIER_DEPOSIT: u64 = 250_000_000; // EURC 6 decimals: 250 EURC

#[program]
pub mod payfreight_escrow_eur {
    use super::*;
        pub fn initialize_escrow_eur(
        ctx: Context<InitializeEscrowEur>,
        order_id: String,
        freight_amount: u64,
                cancellation_cutoff: i64,
        loading_day_start: i64,
        loading_day_end: i64,
        accepted_at: i64,
    ) -> Result<()> {
        require!(!order_id.is_empty() && order_id.len() <= 32, EscrowError::InvalidOrder);
        require!(freight_amount > 0, EscrowError::InvalidAmount);
        let now = Clock::get()?.unix_timestamp;
               require!(
    cancellation_cutoff == loading_day_start,
    EscrowError::InvalidCancellationCutoff
);
                    let loading_day_duration = loading_day_end
            .checked_sub(loading_day_start)
            .ok_or(EscrowError::Overflow)?;

        require!(
            loading_day_end > now
                && loading_day_duration >= 82_800
                && loading_day_duration <= 90_000,
            EscrowError::InvalidLoadingDay
        );
        let e = &mut ctx.accounts.escrow;
        e.shipper = ctx.accounts.shipper.key();
        e.carrier = ctx.accounts.carrier.key();
                    require!(
            e.shipper != e.carrier,
            EscrowError::UnauthorizedAction
        );
        require_keys_eq!(
    ctx.accounts.admin.key(),
    PAYFREIGHT_ADMIN,
    EscrowError::UnauthorizedAdmin
);
e.admin = ctx.accounts.admin.key();
        e.mint = ctx.accounts.eurc_mint.key();
        e.vault = ctx.accounts.vault.key();
        e.order_id = order_id;
        e.freight_amount = freight_amount;
        e.carrier_deposit = CARRIER_DEPOSIT;
        e.shipper_deposit = SHIPPER_DEPOSIT;
                    e.freight_amount
            .checked_add(e.shipper_deposit)
            .and_then(|v| v.checked_add(e.carrier_deposit))
            .ok_or(EscrowError::Overflow)?;
        // The authorized administrator attests the recorded acceptance time.
        require!(accepted_at > 0 && accepted_at <= now, EscrowError::InvalidAcceptanceTime);
        let deadline = accepted_at.checked_add(WINDOW_SECONDS).ok_or(EscrowError::Overflow)?;
        require!(now < deadline, EscrowError::FundingExpired);
        e.accepted_at = accepted_at;
        e.deadline = deadline;
        e.shipper_paid = false;
        e.carrier_paid = false;
        e.state = EscrowState::Funding;
        e.dispute_started_at = 0;
        e.cmr_hash = String::new();
                e.bump = ctx.bumps.escrow;

        e.cancellation_cutoff = cancellation_cutoff;
        e.cancellation_requested_at = 0;
        e.cancellation_response_deadline = 0;
        e.cancellation_requested_by = Pubkey::default();
                    e.loading_day_start = loading_day_start;
        e.loading_day_end = loading_day_end;
        e.dispatched = false;
                    e.cancellation_responded = false;
        e.cancellation_accepted = false;
                    e.cancellation_fault_party = Pubkey::default();
        emit!(FundingStarted { escrow: e.key(), deadline: e.deadline });
        Ok(())
    }
    pub fn fund_shipper(ctx: Context<FundShipper>) -> Result<()> {
        let e = &mut ctx.accounts.escrow;
        require!(e.state == EscrowState::Funding, EscrowError::WrongState);
        require!(Clock::get()?.unix_timestamp < e.deadline, EscrowError::FundingExpired);
        require!(!e.shipper_paid, EscrowError::AlreadyFunded);
        let shipper_total = e.freight_amount.checked_add(e.shipper_deposit).ok_or(EscrowError::Overflow)?;
        token::transfer(CpiContext::new(ctx.accounts.token_program.to_account_info(), Transfer {
            from: ctx.accounts.shipper_tokens.to_account_info(), to: ctx.accounts.vault.to_account_info(), authority: ctx.accounts.shipper.to_account_info()
        }), shipper_total)?;
        e.shipper_paid = true;
        if e.carrier_paid { e.state = EscrowState::Secured; }
        emit!(FundingUpdated { escrow: e.key(), shipper_paid: e.shipper_paid, carrier_paid: e.carrier_paid });
        Ok(())
    }
    pub fn fund_carrier(ctx: Context<FundCarrier>) -> Result<()> {
        let e = &mut ctx.accounts.escrow;
        require!(e.state == EscrowState::Funding, EscrowError::WrongState);
        require!(Clock::get()?.unix_timestamp < e.deadline, EscrowError::FundingExpired);
        require!(!e.carrier_paid, EscrowError::AlreadyFunded);
        token::transfer(CpiContext::new(ctx.accounts.token_program.to_account_info(), Transfer {
            from: ctx.accounts.carrier_tokens.to_account_info(), to: ctx.accounts.vault.to_account_info(), authority: ctx.accounts.carrier.to_account_info()
        }), e.carrier_deposit)?;
        e.carrier_paid = true;
        if e.shipper_paid { e.state = EscrowState::Secured; }
        emit!(FundingUpdated { escrow: e.key(), shipper_paid: e.shipper_paid, carrier_paid: e.carrier_paid });
        Ok(())
    }
    /// Anyone can trigger expiry; backend keeper should call at/after deadline.
    /// Refunds both parties atomically if only one or neither funded.
    pub fn expire_and_refund(ctx: Context<ExpireAndRefund>) -> Result<()> {
        let e = &ctx.accounts.escrow;
        require!(e.state == EscrowState::Funding, EscrowError::WrongState);
        require!(Clock::get()?.unix_timestamp >= e.deadline, EscrowError::NotExpired);
        let id = e.order_id.as_bytes();
        let bump = [e.bump];
        let signer: &[&[u8]] = &[b"escrow_eur", id, &bump];
        let signers = &[signer];
        let program = ctx.accounts.token_program.to_account_info();
        if e.shipper_paid {
            token::transfer(CpiContext::new_with_signer(program.clone(), Transfer {
                from: ctx.accounts.vault.to_account_info(), to: ctx.accounts.shipper_tokens.to_account_info(), authority: ctx.accounts.escrow.to_account_info()
            }, signers), e.freight_amount.checked_add(e.shipper_deposit).ok_or(EscrowError::Overflow)?)?;
        }
        if e.carrier_paid {
            token::transfer(CpiContext::new_with_signer(program, Transfer {
                from: ctx.accounts.vault.to_account_info(), to: ctx.accounts.carrier_tokens.to_account_info(), authority: ctx.accounts.escrow.to_account_info()
            }, signers), e.carrier_deposit)?;
        }
        ctx.accounts.escrow.state = EscrowState::Refunded;
        emit!(FundingRefunded { escrow: ctx.accounts.escrow.key() });
        Ok(())
    }

    pub fn transfer_unresolved_to_reserve_eur(
        ctx: Context<TransferUnresolvedToReserveEur>,
    ) -> Result<()> {
        let e = &ctx.accounts.escrow;
        require!(
            matches!(e.state,
                EscrowState::Disputed |
                EscrowState::Frozen |
                EscrowState::FrozenDisputed |
                EscrowState::CancellationDisputed |
                EscrowState::FrozenCancellationDisputed),
            EscrowError::WrongState
        );
        require!(e.dispute_started_at > 0, EscrowError::WrongState);
        let deadline = e.dispute_started_at
            .checked_add(30 * 24 * 60 * 60)
            .ok_or(EscrowError::Overflow)?;
        require!(Clock::get()?.unix_timestamp >= deadline,
            EscrowError::NotExpired);

        let amount = ctx.accounts.vault.amount;
        require!(amount > 0, EscrowError::InvalidAmount);
        let bump = [e.bump];
        let signer: &[&[u8]] =
            &[b"escrow_eur", e.order_id.as_bytes(), &bump];

        token::transfer(
            CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.vault.to_account_info(),
                    to: ctx.accounts.reserve_tokens.to_account_info(),
                    authority: e.to_account_info(),
                },
                &[signer],
            ),
            amount,
        )?;

        ctx.accounts.escrow.state = EscrowState::TransferredToReserve;
        emit!(UnresolvedFundsTransferred {
            escrow: ctx.accounts.escrow.key(),
            amount,
        });
        Ok(())
    }

    pub fn freeze_escrow_eur(ctx: Context<FreezeEscrowEur>) -> Result<()> {
    let e = &mut ctx.accounts.escrow;

       require!(
        e.state == EscrowState::Secured
            || e.state == EscrowState::Disputed
            || e.state == EscrowState::CancellationDisputed,
        EscrowError::WrongState
    );

      if e.state == EscrowState::Secured {
        e.dispute_started_at = Clock::get()?.unix_timestamp;
    }
    e.state = match e.state {
        EscrowState::Disputed => EscrowState::FrozenDisputed,
        EscrowState::CancellationDisputed => EscrowState::FrozenCancellationDisputed,
        EscrowState::Secured => EscrowState::Frozen,
        _ => return err!(EscrowError::WrongState),
    };

    emit!(EscrowFrozenEvent {
        escrow: e.key(),
        frozen_by: ctx.accounts.admin.key(),
    });

    Ok(())
}
    pub fn unfreeze_escrow_eur(ctx: Context<FreezeEscrowEur>) -> Result<()> {
    let e = &mut ctx.accounts.escrow;

       e.state = match e.state {
        EscrowState::Frozen => EscrowState::Secured,
        EscrowState::FrozenDisputed => EscrowState::Disputed,
        EscrowState::FrozenCancellationDisputed => EscrowState::CancellationDisputed,
        _ => return err!(EscrowError::WrongState),
    };

    Ok(())
}
    pub fn raise_dispute_eur(ctx: Context<RaiseDisputeEur>) -> Result<()> {
    let e = &mut ctx.accounts.escrow;

    require!(
        e.state == EscrowState::Secured && e.dispatched,
        EscrowError::WrongState
    );

    let caller = ctx.accounts.authority.key();

    require!(
        caller == e.shipper || caller == e.carrier || (caller == e.admin && caller == PAYFREIGHT_ADMIN),
        EscrowError::UnauthorizedAction
    );

    e.state = EscrowState::Disputed;
        e.dispute_started_at = Clock::get()?.unix_timestamp;

    emit!(DisputeRaised {
        escrow: e.key(),
        raised_by: caller,
    });

    Ok(())
}
       pub fn resolve_dispute_eur_v2(
        ctx: Context<ResolveDisputeWithFeesEur>,
        recognized_freight: u64,
        deposits_to_carrier: u64,
        decision_hash: [u8; 32],
    ) -> Result<()> {
        let e = &ctx.accounts.escrow;
        require!(decision_hash != [0u8; 32], EscrowError::InvalidDocument);
        require!(e.state == EscrowState::Disputed && e.dispatched && e.shipper_paid && e.carrier_paid, EscrowError::WrongState);
        let deposits = e.shipper_deposit.checked_add(e.carrier_deposit).ok_or(EscrowError::Overflow)?;
        let expected_total = e.freight_amount.checked_add(deposits).ok_or(EscrowError::Overflow)?;
        require!(recognized_freight <= e.freight_amount && deposits_to_carrier == e.carrier_deposit, EscrowError::InvalidResolutionAmounts);
        require!(ctx.accounts.vault.amount >= expected_total, EscrowError::InvalidResolutionAmounts);
        let total_fee = ((recognized_freight as u128) * 300 / 10_000) as u64;
        let treasury_fee = ((recognized_freight as u128) * 250 / 10_000) as u64;
        let reserve_fee = total_fee.checked_sub(treasury_fee).ok_or(EscrowError::Overflow)?;
        let amount_to_shipper = e.freight_amount.checked_sub(recognized_freight)
            .and_then(|v| v.checked_add(deposits - deposits_to_carrier)).ok_or(EscrowError::Overflow)?;
        let amount_to_carrier = recognized_freight.checked_sub(total_fee)
            .and_then(|v| v.checked_add(deposits_to_carrier)).ok_or(EscrowError::Overflow)?;
        let bump = [e.bump];
        let signer: &[&[u8]] = &[b"escrow_eur", e.order_id.as_bytes(), &bump];
        let signers = &[signer];
        let program = ctx.accounts.token_program.to_account_info();
        for (destination, amount) in [
            (ctx.accounts.shipper_tokens.to_account_info(), amount_to_shipper),
            (ctx.accounts.carrier_tokens.to_account_info(), amount_to_carrier),
            (ctx.accounts.treasury_tokens.to_account_info(), treasury_fee),
            (ctx.accounts.reserve_tokens.to_account_info(), reserve_fee),
        ] {
            if amount > 0 {
                token::transfer(CpiContext::new_with_signer(program.clone(), Transfer {
                    from: ctx.accounts.vault.to_account_info(), to: destination,
                    authority: ctx.accounts.escrow.to_account_info(),
                }, signers), amount)?;
            }
        }
        ctx.accounts.escrow.state = EscrowState::Completed;
        emit!(DisputeResolved {
            escrow: ctx.accounts.escrow.key(), resolved_by: ctx.accounts.admin.key(),
            amount_to_shipper, amount_to_carrier, decision_hash,
        });
        emit!(ArbitrationFees { escrow: ctx.accounts.escrow.key(), recognized_freight,
            deposits_to_carrier, treasury_fee, reserve_fee });
        Ok(())
    }
    pub fn confirm_dispatch_eur(
        ctx: Context<FreezeEscrowEur>,
    ) -> Result<()> {
        let e = &mut ctx.accounts.escrow;

        require!(
            e.state == EscrowState::Secured,
            EscrowError::WrongState
        );

        require!(
            !e.dispatched && e.cancellation_requested_by == Pubkey::default(),
            EscrowError::WrongState
        );

        e.dispatched = true;
        e.cancellation_requested_by = Pubkey::default();
        e.cancellation_requested_at = 0;
        e.cancellation_response_deadline = 0;
        e.cancellation_responded = false;
        e.cancellation_accepted = false;
        e.cancellation_fault_party = Pubkey::default();

        Ok(())
    }
        pub fn request_cancellation_eur(
        ctx: Context<RaiseDisputeEur>,
    ) -> Result<()> {
        let e = &mut ctx.accounts.escrow;
        let now = Clock::get()?.unix_timestamp;
        let caller = ctx.accounts.authority.key();

        require!(
            e.state == EscrowState::Secured,
            EscrowError::WrongState
        );

        require!(
            caller == e.shipper || caller == e.carrier,
            EscrowError::UnauthorizedAction
        );

        require!(
            !e.dispatched && e.cmr_hash.is_empty(),
            EscrowError::WrongState
        );

        // Cancellation requests are allowed until dispatch, including delayed loading.
        require!(e.shipper_paid && e.carrier_paid, EscrowError::WrongState);

        require!(
            e.cancellation_requested_by == Pubkey::default(),
            EscrowError::WrongState
        );

                e.cancellation_requested_by = caller;
        e.cancellation_requested_at = now;
        e.cancellation_fault_party = Pubkey::default();
        e.cancellation_responded = false;
        e.cancellation_accepted = false;
        e.cancellation_response_deadline = now
            .checked_add(CANCELLATION_RESPONSE_SECONDS)
            .ok_or(EscrowError::Overflow)?;

        Ok(())
    }
        pub fn respond_to_cancellation_eur(
        ctx: Context<RaiseDisputeEur>,
        accepted: bool,
    ) -> Result<()> {
        let e = &mut ctx.accounts.escrow;
        let caller = ctx.accounts.authority.key();
        let now = Clock::get()?.unix_timestamp;

        require!(
            e.state == EscrowState::Secured
                || e.state == EscrowState::CancellationDisputed
                || e.state == EscrowState::FrozenCancellationDisputed
                || e.state == EscrowState::Frozen,
            EscrowError::WrongState
        );

        require!(
            !e.dispatched && e.cancellation_requested_by != Pubkey::default(),
            EscrowError::WrongState
        );

        require!(
            (caller == e.shipper || caller == e.carrier)
                && caller != e.cancellation_requested_by,
            EscrowError::UnauthorizedAction
        );

        require!(
            now < e.cancellation_response_deadline,
            EscrowError::WrongState
        );

        require!(
            !e.cancellation_responded,
            EscrowError::WrongState
        );

        e.cancellation_responded = true;
        e.cancellation_accepted = accepted;

        Ok(())
    }
        pub fn confirm_cancellation_eur(
        ctx: Context<ResolveDisputeEur>,
    ) -> Result<()> {
        let e = &ctx.accounts.escrow;
        require!(
            e.cancellation_responded || Clock::get()?.unix_timestamp >= e.cancellation_response_deadline,
            EscrowError::NotExpired
        );

        require!(
            e.state == EscrowState::Secured,
            EscrowError::WrongState
        );

        require!(
            e.shipper_paid && e.carrier_paid,
            EscrowError::WrongState
        );

        require!(
            !e.dispatched && e.cmr_hash.is_empty(),
            EscrowError::WrongState
        );

        require!(
            e.cancellation_requested_by != Pubkey::default(),
            EscrowError::WrongState
        );

               let id = e.order_id.as_bytes();
        let bump = [e.bump];
        let signer: &[&[u8]] = &[b"escrow_eur", id, &bump];
        let signers = &[signer];

        token::transfer(
            CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.vault.to_account_info(),
                    to: ctx.accounts.shipper_tokens.to_account_info(),
                    authority: ctx.accounts.escrow.to_account_info(),
                },
                signers,
            ),
            e.freight_amount,
        )?;

        ctx.accounts.escrow.state = EscrowState::CancellationDisputed;
        ctx.accounts.escrow.dispute_started_at = Clock::get()?.unix_timestamp;

        Ok(())
    }
        pub fn determine_cancellation_fault_eur(
        ctx: Context<FreezeEscrowEur>,
        fault_party: Pubkey,
    ) -> Result<()> {
        let e = &mut ctx.accounts.escrow;

        require!(
            e.state == EscrowState::CancellationDisputed,
            EscrowError::WrongState
        );

        require!(
            fault_party == e.shipper || fault_party == e.carrier,
            EscrowError::UnauthorizedAction
        );

        require!(
            e.cancellation_fault_party == Pubkey::default(),
            EscrowError::WrongState
        );

        require!(
            e.cancellation_responded || Clock::get()?.unix_timestamp >= e.cancellation_response_deadline,
            EscrowError::NotExpired
        );
        e.cancellation_fault_party = fault_party;

        Ok(())
    }
    pub fn resolve_cancellation_eur(
        ctx: Context<ResolveDisputeEur>,
        amount_to_shipper: u64,
        amount_to_carrier: u64,
        decision_hash: [u8; 32],
    ) -> Result<()> {
        let e = &ctx.accounts.escrow;

        require!(
            e.state == EscrowState::CancellationDisputed,
            EscrowError::WrongState
        );

        require!(
            decision_hash != [0u8; 32],
            EscrowError::InvalidDocument
        );

        let expected_total = e.shipper_deposit
            .checked_add(e.carrier_deposit)
            .ok_or(EscrowError::Overflow)?;

        require!(e.cancellation_responded || Clock::get()?.unix_timestamp >= e.cancellation_response_deadline, EscrowError::NotExpired);
        require!(
            (e.cancellation_fault_party == e.carrier && amount_to_shipper == expected_total && amount_to_carrier == 0)
            || (e.cancellation_fault_party == e.shipper && amount_to_carrier == expected_total && amount_to_shipper == 0)
            || (e.cancellation_fault_party == Pubkey::default() && amount_to_shipper == e.shipper_deposit && amount_to_carrier == e.carrier_deposit),
            EscrowError::InvalidResolutionAmounts
        );

        let proposed_total = amount_to_shipper
            .checked_add(amount_to_carrier)
            .ok_or(EscrowError::Overflow)?;

        require!(
            proposed_total == expected_total,
            EscrowError::InvalidResolutionAmounts
        );

              require!(
            ctx.accounts.vault.amount >= expected_total,
            EscrowError::InvalidResolutionAmounts
        );

        let id = e.order_id.as_bytes();
        let bump = [e.bump];
        let signer: &[&[u8]] = &[b"escrow_eur", id, &bump];
        let signers = &[signer];

        let program = ctx.accounts.token_program.to_account_info();

        for (destination, amount) in [
            (
                ctx.accounts.shipper_tokens.to_account_info(),
                amount_to_shipper
            ),
            (
                ctx.accounts.carrier_tokens.to_account_info(),
                amount_to_carrier
            ),
        ] {
            if amount > 0 {
                token::transfer(
                    CpiContext::new_with_signer(
                        program.clone(),
                        Transfer {
                            from: ctx.accounts.vault.to_account_info(),
                            to: destination,
                            authority: ctx.accounts.escrow.to_account_info(),
                        },
                        signers,
                    ),
                    amount,
                )?;
            }
        }

        ctx.accounts.escrow.state = EscrowState::CancellationResolved;

        emit!(DisputeResolved {
            escrow: ctx.accounts.escrow.key(),
            resolved_by: ctx.accounts.admin.key(),
            amount_to_shipper,
            amount_to_carrier,
            decision_hash,
        });

        Ok(())
    }
    /// Keeper may settle after 24h only if verified fault is recorded and no response was received.
    pub fn finalize_cancellation_timeout_eur(ctx: Context<ExpireAndRefund>) -> Result<()> {
        let e = &ctx.accounts.escrow;
        require!(e.state == EscrowState::CancellationDisputed, EscrowError::WrongState);
        require!(Clock::get()?.unix_timestamp >= e.cancellation_response_deadline, EscrowError::NotExpired);
        require!(!e.cancellation_responded, EscrowError::WrongState);
        let destination = if e.cancellation_fault_party == e.carrier {
            ctx.accounts.shipper_tokens.to_account_info()
        } else if e.cancellation_fault_party == e.shipper {
            ctx.accounts.carrier_tokens.to_account_info()
        } else {
            return err!(EscrowError::UnauthorizedAction);
        };
        let amount = e.shipper_deposit.checked_add(e.carrier_deposit).ok_or(EscrowError::Overflow)?;
        let bump = [e.bump];
        let signer: &[&[u8]] = &[b"escrow_eur", e.order_id.as_bytes(), &bump];
        token::transfer(CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            Transfer { from: ctx.accounts.vault.to_account_info(), to: destination, authority: e.to_account_info() },
            &[signer],
        ), amount)?;
        ctx.accounts.escrow.state = EscrowState::CancellationResolved;
        emit!(CancellationTimeoutResolved {
            escrow: ctx.accounts.escrow.key(),
            fault_party: ctx.accounts.escrow.cancellation_fault_party,
            amount,
        });
        Ok(())
    }

    /// Clear an unverified cancellation request after checking evidence.
    pub fn dismiss_cancellation_eur(ctx: Context<FreezeEscrowEur>) -> Result<()> {
        let e = &mut ctx.accounts.escrow;
        require!(e.state == EscrowState::Secured, EscrowError::WrongState);
        require!(e.cancellation_requested_by != Pubkey::default(), EscrowError::WrongState);
        require!(
            Clock::get()?.unix_timestamp >= e.cancellation_response_deadline,
            EscrowError::NotExpired
        );
        e.cancellation_requested_by = Pubkey::default();
        e.cancellation_requested_at = 0;
        e.cancellation_response_deadline = 0;
        e.cancellation_responded = false;
        e.cancellation_accepted = false;
        e.cancellation_fault_party = Pubkey::default();
        Ok(())
    }

    pub fn mutual_cancel_eur(
        ctx: Context<MutualCancelEur>,
    ) -> Result<()> {
        let e = &ctx.accounts.escrow;

        require!(
            e.state == EscrowState::Secured,
            EscrowError::WrongState
        );

        require!(
            e.shipper_paid && e.carrier_paid,
            EscrowError::WrongState
        );

        // Both parties sign: mutual cancellation is allowed until dispatch.

               require!(
            !e.dispatched && e.cmr_hash.is_empty(),
            EscrowError::WrongState
        );

        let shipper_refund = e.freight_amount
            .checked_add(e.shipper_deposit)
            .ok_or(EscrowError::Overflow)?;

        let id = e.order_id.as_bytes();
        let bump = [e.bump];
        let signer: &[&[u8]] = &[b"escrow_eur", id, &bump];
        let signers = &[signer];

        let program = ctx.accounts.token_program.to_account_info();

        for (destination, amount) in [
            (
                ctx.accounts.shipper_tokens.to_account_info(),
                shipper_refund
            ),
            (
                ctx.accounts.carrier_tokens.to_account_info(),
                e.carrier_deposit
            ),
        ] {
            token::transfer(
                CpiContext::new_with_signer(
                    program.clone(),
                    Transfer {
                        from: ctx.accounts.vault.to_account_info(),
                        to: destination,
                        authority: ctx.accounts.escrow.to_account_info(),
                    },
                    signers,
                ),
                amount,
            )?;
        }

        ctx.accounts.escrow.state = EscrowState::Cancelled;

        Ok(())
    }
    pub fn upload_cmr_eur(ctx: Context<UploadCmrEur>, cmr_hash: String) -> Result<()> {
        require!(!cmr_hash.is_empty() && cmr_hash.len() <= 128, EscrowError::InvalidDocument);
        let e = &mut ctx.accounts.escrow;
        require!(e.state == EscrowState::Secured, EscrowError::WrongState);
        require!(e.dispatched, EscrowError::WrongState);
        e.cmr_hash = cmr_hash;
        Ok(())
    }
    /// Admin-approved CMR release; returns both parties' collateral.
    /// Fee: 1% Treasury and 0.5% Reserve; carrier receives the remainder.
    pub fn approve_and_release_eur_v2(
    ctx: Context<ApproveAndReleaseEur>,
    expected_cmr_hash: String,
) -> Result<()> {
        let e = &ctx.accounts.escrow;
        require!(e.state == EscrowState::Secured, EscrowError::WrongState);
        require!(e.dispatched, EscrowError::WrongState);
        require!(
    !expected_cmr_hash.is_empty()
        && e.cmr_hash == expected_cmr_hash,
    EscrowError::InvalidDocument
);
      let total_fee = (e.freight_amount as u128)
    .checked_mul(150).ok_or(EscrowError::Overflow)? / 10_000;
let treasury_fee = (e.freight_amount as u128)
    .checked_mul(100).ok_or(EscrowError::Overflow)? / 10_000;

let total_fee = u64::try_from(total_fee).map_err(|_| EscrowError::Overflow)?;
let treasury_fee = u64::try_from(treasury_fee).map_err(|_| EscrowError::Overflow)?;
let reserve_fee = total_fee.checked_sub(treasury_fee).ok_or(EscrowError::Overflow)?;
let payout = e.freight_amount.checked_sub(total_fee).ok_or(EscrowError::Overflow)?;
        let id = e.order_id.as_bytes(); let bump = [e.bump];
        let signer: &[&[u8]] = &[b"escrow_eur", id, &bump]; let signers = &[signer];
        let program = ctx.accounts.token_program.to_account_info();
        for (destination, amount) in [
            (ctx.accounts.carrier_tokens.to_account_info(), payout.checked_add(e.carrier_deposit).ok_or(EscrowError::Overflow)?),
            (ctx.accounts.shipper_tokens.to_account_info(), e.shipper_deposit),
            (ctx.accounts.treasury_tokens.to_account_info(), treasury_fee),
(ctx.accounts.reserve_tokens.to_account_info(), reserve_fee)
        ] {
            if amount > 0 { token::transfer(CpiContext::new_with_signer(program.clone(), Transfer {
                from: ctx.accounts.vault.to_account_info(), to: destination, authority: ctx.accounts.escrow.to_account_info()
            }, signers), amount)?; }
        }
        ctx.accounts.escrow.state = EscrowState::Completed;
        Ok(())
    }
}

#[derive(Accounts)]
#[instruction(order_id: String)]
pub struct InitializeEscrowEur<'info> {
    /// CHECK: designated shipper authorized by admin
    pub shipper: UncheckedAccount<'info>,
    /// CHECK: stored as designated carrier, used to validate token owner in subsequent instructions
    pub carrier: UncheckedAccount<'info>,
    /// CHECK: designated release authority
        #[account(mut)] pub admin: Signer<'info>,
    #[account(init, payer = admin, space = 8 + EscrowAccountEur::SPACE,
        seeds = [b"escrow_eur", order_id.as_bytes()], bump)]
    pub escrow: Account<'info, EscrowAccountEur>,
    #[account(init, payer = admin, token::mint = eurc_mint, token::authority = escrow,
        seeds = [b"eurc_vault_eur", order_id.as_bytes()], bump)]
    pub vault: Account<'info, TokenAccount>,
    #[account(constraint = eurc_mint.key() == EURC_MINT && eurc_mint.decimals == 6 @ EscrowError::InvalidMint)]
    pub eurc_mint: Account<'info, Mint>,
    pub system_program: Program<'info, System>,
    pub token_program: Program<'info, Token>,
    pub rent: Sysvar<'info, Rent>,
}
#[derive(Accounts)]
pub struct FundShipper<'info> {
    #[account(mut, has_one = shipper, has_one = vault)] pub escrow: Account<'info, EscrowAccountEur>,
    pub shipper: Signer<'info>,
    #[account(mut, constraint = shipper_tokens.owner == shipper.key() && shipper_tokens.mint == escrow.mint)] pub shipper_tokens: Account<'info, TokenAccount>,
    #[account(mut, constraint = vault.mint == escrow.mint && vault.owner == escrow.key())] pub vault: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}
#[derive(Accounts)]
pub struct MutualCancelEur<'info> {
    #[account(
        mut,
        has_one = shipper,
        has_one = carrier,
        has_one = vault
    )]
    pub escrow: Account<'info, EscrowAccountEur>,

    pub shipper: Signer<'info>,
    pub carrier: Signer<'info>,

    #[account(
        mut,
        constraint = vault.mint == escrow.mint,
        constraint = vault.owner == escrow.key()
    )]
    pub vault: Account<'info, TokenAccount>,

    #[account(
        mut,
        constraint = shipper_tokens.owner == escrow.shipper,
        constraint = shipper_tokens.mint == escrow.mint
    )]
    pub shipper_tokens: Account<'info, TokenAccount>,

    #[account(
        mut,
        constraint = carrier_tokens.owner == escrow.carrier,
        constraint = carrier_tokens.mint == escrow.mint
    )]
    pub carrier_tokens: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
}
#[derive(Accounts)]
pub struct ResolveDisputeEur<'info> {
    #[account(
        mut,
        has_one = admin,
        has_one = vault,
        constraint = admin.key() == PAYFREIGHT_ADMIN
            @ EscrowError::UnauthorizedAdmin
    )]
    pub escrow: Account<'info, EscrowAccountEur>,

    pub admin: Signer<'info>,

    #[account(
        mut,
        constraint = vault.mint == escrow.mint,
        constraint = vault.owner == escrow.key()
    )]
    pub vault: Account<'info, TokenAccount>,

    #[account(
        mut,
        constraint = shipper_tokens.owner == escrow.shipper,
        constraint = shipper_tokens.mint == escrow.mint
    )]
    pub shipper_tokens: Account<'info, TokenAccount>,

    #[account(
        mut,
        constraint = carrier_tokens.owner == escrow.carrier,
        constraint = carrier_tokens.mint == escrow.mint
    )]
    pub carrier_tokens: Account<'info, TokenAccount>,

    pub token_program: Program<'info, Token>,
}
#[derive(Accounts)]
pub struct ResolveDisputeWithFeesEur<'info> {
    #[account(
        mut,
        has_one = admin,
        has_one = vault,
        constraint = admin.key() == PAYFREIGHT_ADMIN
            @ EscrowError::UnauthorizedAdmin
    )]
    pub escrow: Account<'info, EscrowAccountEur>,

    pub admin: Signer<'info>,

    #[account(
        mut,
        constraint = vault.mint == escrow.mint,
        constraint = vault.owner == escrow.key()
    )]
    pub vault: Account<'info, TokenAccount>,

    #[account(
        mut,
        constraint = shipper_tokens.owner == escrow.shipper,
        constraint = shipper_tokens.mint == escrow.mint
    )]
    pub shipper_tokens: Account<'info, TokenAccount>,

    #[account(
        mut,
        constraint = carrier_tokens.owner == escrow.carrier,
        constraint = carrier_tokens.mint == escrow.mint
    )]
    pub carrier_tokens: Account<'info, TokenAccount>,

    #[account(mut, constraint = treasury_tokens.owner == PAYFREIGHT_TREASURY && treasury_tokens.mint == escrow.mint)]
    pub treasury_tokens: Account<'info, TokenAccount>,
    #[account(mut, constraint = reserve_tokens.owner == PAYFREIGHT_RESERVE && reserve_tokens.mint == escrow.mint)]
    pub reserve_tokens: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}
#[derive(Accounts)]
pub struct FundCarrier<'info> {
    #[account(mut, has_one = carrier, has_one = vault)] pub escrow: Account<'info, EscrowAccountEur>,
    pub carrier: Signer<'info>,
    #[account(mut, constraint = carrier_tokens.owner == carrier.key() && carrier_tokens.mint == escrow.mint)] pub carrier_tokens: Account<'info, TokenAccount>,
    #[account(mut, constraint = vault.mint == escrow.mint && vault.owner == escrow.key())] pub vault: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}
#[derive(Accounts)]
pub struct ExpireAndRefund<'info> {
    #[account(mut, has_one = vault)] pub escrow: Account<'info, EscrowAccountEur>,
    #[account(mut, constraint = vault.mint == escrow.mint && vault.owner == escrow.key())] pub vault: Account<'info, TokenAccount>,
    #[account(mut, constraint = shipper_tokens.owner == escrow.shipper && shipper_tokens.mint == escrow.mint)] pub shipper_tokens: Account<'info, TokenAccount>,
    #[account(mut, constraint = carrier_tokens.owner == escrow.carrier && carrier_tokens.mint == escrow.mint)] pub carrier_tokens: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}
#[derive(Accounts)]
pub struct FreezeEscrowEur<'info> {
    #[account(
        mut,
        has_one = admin,
        constraint = admin.key() == PAYFREIGHT_ADMIN
            @ EscrowError::UnauthorizedAdmin
    )]
    pub escrow: Account<'info, EscrowAccountEur>,

    pub admin: Signer<'info>,
}
#[derive(Accounts)]
pub struct RaiseDisputeEur<'info> {
    #[account(mut)]
    pub escrow: Account<'info, EscrowAccountEur>,

    pub authority: Signer<'info>,
}
#[derive(Accounts)]
pub struct UploadCmrEur<'info> {
    #[account(mut, has_one = carrier)] pub escrow: Account<'info, EscrowAccountEur>,
    pub carrier: Signer<'info>,
}
#[derive(Accounts)]
pub struct ApproveAndReleaseEur<'info> {
    #[account(mut, has_one = admin, has_one = vault)] pub escrow: Account<'info, EscrowAccountEur>,
    pub admin: Signer<'info>,
    #[account(mut, constraint = vault.mint == escrow.mint && vault.owner == escrow.key())] pub vault: Account<'info, TokenAccount>,
    #[account(mut, constraint = carrier_tokens.owner == escrow.carrier && carrier_tokens.mint == escrow.mint)] pub carrier_tokens: Account<'info, TokenAccount>,
    #[account(mut, constraint = shipper_tokens.owner == escrow.shipper && shipper_tokens.mint == escrow.mint)] pub shipper_tokens: Account<'info, TokenAccount>,
   #[account(mut, constraint = treasury_tokens.owner == PAYFREIGHT_TREASURY && treasury_tokens.mint == escrow.mint)] pub treasury_tokens: Account<'info, TokenAccount>,
#[account(mut, constraint = reserve_tokens.owner == PAYFREIGHT_RESERVE && reserve_tokens.mint == escrow.mint)] pub reserve_tokens: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}
#[account]
pub struct EscrowAccountEur {
    pub shipper: Pubkey, pub carrier: Pubkey, pub admin: Pubkey, pub mint: Pubkey, pub vault: Pubkey,
    pub order_id: String, pub freight_amount: u64, pub shipper_deposit: u64, pub carrier_deposit: u64,
    pub accepted_at: i64, pub deadline: i64, pub shipper_paid: bool, pub carrier_paid: bool,
        pub state: EscrowState, pub cmr_hash: String, pub bump: u8,
    pub cancellation_cutoff: i64,
    pub cancellation_requested_at: i64,
    pub cancellation_response_deadline: i64,
    pub cancellation_requested_by: Pubkey,
        pub loading_day_start: i64,
    pub loading_day_end: i64,
    pub dispatched: bool,
        pub cancellation_responded: bool,
    pub cancellation_accepted: bool,
        pub cancellation_fault_party: Pubkey,
    pub dispute_started_at: i64,
}
impl EscrowAccountEur {
    pub const SPACE: usize =
        32*5 + 4+32 + 8*3 + 8*2 + 1*2 + 1 + 4+128 + 1
                + 8*3 + 32
                       + 8*2 + 1
        + 2
        + 32 + 8;
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq)]
pub enum EscrowState {
    Funding,
    Secured,
    Refunded,
    Completed,
    Disputed,
    Frozen,
    FrozenDisputed,
    Cancelled,
    CancellationDisputed,
    FrozenCancellationDisputed,
    CancellationResolved,
    TransferredToReserve,
}
#[event] pub struct FundingStarted { pub escrow: Pubkey, pub deadline: i64 }
#[event] pub struct FundingUpdated { pub escrow: Pubkey, pub shipper_paid: bool, pub carrier_paid: bool }
#[event] pub struct FundingRefunded { pub escrow: Pubkey }
#[event]
pub struct DisputeRaised {
    pub escrow: Pubkey,
    pub raised_by: Pubkey,
}
#[event]
pub struct EscrowFrozenEvent {
    pub escrow: Pubkey,
    pub frozen_by: Pubkey,
}
#[event]
pub struct DisputeResolved {
    pub escrow: Pubkey,
    pub resolved_by: Pubkey,
    pub amount_to_shipper: u64,
    pub amount_to_carrier: u64,
    pub decision_hash: [u8; 32],
}
#[event]
pub struct ArbitrationFees {
    pub escrow: Pubkey,
    pub recognized_freight: u64,
    pub deposits_to_carrier: u64,
    pub treasury_fee: u64,
    pub reserve_fee: u64,
}

#[error_code]
pub enum EscrowError {
    #[msg("Invalid order ID")] InvalidOrder,
    #[msg("EURC mint must use 6 decimals")] InvalidMint,
    #[msg("Amount must be positive")] InvalidAmount,
    #[msg("Escrow is not in the required state")] WrongState,
    #[msg("45-minute funding window has expired")] FundingExpired,
    #[msg("Deposit already received")] AlreadyFunded,
    #[msg("Funding deadline has not passed")] NotExpired,
    #[msg("Invalid CMR document hash")] InvalidDocument,
    #[msg("Arithmetic overflow")] Overflow,
    #[msg("Unauthorized PayFreight administrator")]
UnauthorizedAdmin,
    #[msg("Escrow funds are frozen")]
EscrowFrozen,

#[msg("Escrow is under dispute")]
EscrowDisputed,

#[msg("Only the authorized party can perform this action")]
UnauthorizedAction,

#[msg("Invalid dispute resolution amounts")]
InvalidResolutionAmounts,
        #[msg("Invalid cancellation cutoff")]
    InvalidCancellationCutoff,
        #[msg("Invalid loading day")]
    InvalidLoadingDay,
    #[msg("Invalid acceptance timestamp")]
    InvalidAcceptanceTime,
}
#[cfg(not(feature = "no-entrypoint"))]
solana_security_txt::security_txt! {
    name: "PayFreight",
    project_url: "https://www.payfreight.io",
    contacts: "email:dejan@payfreight.io",
    policy: "https://www.payfreight.io/security-policy.html",
    preferred_languages: "en,sl",
    acknowledgements: "Responsible vulnerability disclosures are welcome."
}

#[event]
pub struct CancellationTimeoutResolved {
    pub escrow: Pubkey,
    pub fault_party: Pubkey,
    pub amount: u64,
}

#[derive(Accounts)]
pub struct TransferUnresolvedToReserveEur<'info> {
    #[account(mut, has_one = vault)]
    pub escrow: Account<'info, EscrowAccountEur>,
    #[account(mut, constraint = vault.mint == escrow.mint,
        constraint = vault.owner == escrow.key())]
    pub vault: Account<'info, TokenAccount>,
    #[account(mut,
        constraint = reserve_tokens.owner == PAYFREIGHT_RESERVE,
        constraint = reserve_tokens.mint == escrow.mint)]
    pub reserve_tokens: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
}

#[event]
pub struct UnresolvedFundsTransferred {
    pub escrow: Pubkey,
    pub amount: u64,
}
