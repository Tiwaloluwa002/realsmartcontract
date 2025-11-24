use anchor_lang::prelude::*;
use solana_program::instruction::Instruction;
use solana_program::program::invoke_signed;
use anchor_spl::token::Token;
use crate::state::{Market, BuybackState};
use crate::errors::TokenMillError;
use spl_token::instruction::AuthorityType as SplAuthorityType;
use spl_token::state::Mint as SplMint;
use std::convert::TryInto;

#[event]
pub struct MigrationEvent {
    pub market: Pubkey,
    pub triggered_by: Pubkey,
    pub total_buyback_lamports: u64,
}

#[derive(Accounts)]
pub struct PerformMigration<'info> {
    #[account(mut, has_one = config @ TokenMillError::InvalidConfigAccount)]
    pub market: AccountLoader<'info, Market>,

    /// Config account referenced by the market
    pub config: Account<'info, crate::state::TokenMillConfig>,

    #[account(mut)]
    pub buyback_state: Account<'info, BuybackState>,

    #[account(mut)]
    /// The creator account to receive the creator payout
    pub creator: UncheckedAccount<'info>,

    pub authority: Signer<'info>,

    /// Optional: the Raydium program (or other on-chain program) to CPI for LP creation / burning.
    /// If present, instruction bytes for the target program may be provided as instruction args
    /// and this program will invoke them signed by the market PDA.
    pub external_program: UncheckedAccount<'info>,

    /// Optional LP mint account created by the external DEX flow. Required if forwarding LP create/burn.
    #[account(mut)]
    pub lp_mint: UncheckedAccount<'info>,

    /// The base token mint whose authorities will be revoked
    #[account(mut)]
    pub base_mint: UncheckedAccount<'info>,

    /// The quote token mint whose authorities will be revoked
    #[account(mut)]
    pub quote_mint: UncheckedAccount<'info>,

    pub token_program: Program<'info, Token>,

    pub system_program: Program<'info, System>,
}
pub fn handler(ctx: Context<PerformMigration>, force: bool, create_lp_ix: Option<Vec<u8>>, burn_lp_ix: Option<Vec<u8>>) -> Result<()> {
    let mut market = ctx.accounts.market.load_mut()?;
    let bb = ctx.accounts.buyback_state.load()?;

    // readiness: either 80% of tokens sold OR buyback lamports >= configured threshold
    let supply = market.total_supply;
    let sold_threshold = supply
        .checked_mul(80)
        .ok_or(error!(TokenMillError::MathOverflow))?
        .checked_div(100)
        .ok_or(error!(TokenMillError::MathOverflow))?;

    let sold_ready = market.total_sold >= sold_threshold;
    let buyback_ready = (bb.total_buyback_lamports as u128) >= (ctx.accounts.config.migration_threshold_lamports as u128);

    if !sold_ready && !buyback_ready && !force {
        return Err(error!(TokenMillError::InvalidMarketState));
    }

    // mark migrated
    market.is_migrated = 1u8;

    // Compute creator payout: pay any pending creator fees plus a fixed creator bonus (~200 SOL)
    let pending_creator = market.fees.pending_creator_fees as u128;
    let fixed_bonus: u128 = 200u128.checked_mul(1_000_000_000u128).ok_or(error!(TokenMillError::MathOverflow))?;
    let mut creator_payout_u128 = pending_creator.checked_add(fixed_bonus).ok_or(error!(TokenMillError::MathOverflow))?;

    // Cap payout to available lamports in market PDA to avoid failing the tx
    let market_lamports = ctx.accounts.market.to_account_info().lamports() as u128;
    if creator_payout_u128 > market_lamports {
        creator_payout_u128 = market_lamports; // pay as much as possible
    }

    let creator_payout: u64 = creator_payout_u128 as u64;
    if creator_payout > 0 {
        // zero out pending creator fees (or subtract what we paid)
        if creator_payout_u128 >= pending_creator {
            market.fees.pending_creator_fees = 0u64;
        } else {
            // partial payment: reduce pending creator fees
            let remaining = pending_creator.checked_sub(creator_payout_u128).ok_or(error!(TokenMillError::MathOverflow))?;
            market.fees.pending_creator_fees = remaining as u64;
        }

        // market PDA pays creator
        let bump = market.bump;
        let seeds: &[&[u8]] = &[
            crate::state::MARKET_PDA_SEED.as_bytes(),
            market.base_token_mint.as_ref(),
            &[bump],
        ];
        let ix = solana_program::system_instruction::transfer(&ctx.accounts.market.to_account_info().key(), &ctx.accounts.creator.key(), creator_payout);
        anchor_lang::solana_program::program::invoke_signed(
            &ix,
            &[
                ctx.accounts.market.to_account_info(),
                ctx.accounts.creator.to_account_info(),
                ctx.accounts.system_program.to_account_info(),
            ],
            &[seeds],
        )?;
    }

    // If the caller supplied Raydium / external program instructions (as raw bytes), we forward
    // them as CPIs signed by the market PDA. Validate the external program against the config
    // whitelist and cap the number of remaining accounts. Also, if LP mint account is supplied
    // verify that create -> burn sequence results in LP supply being burned to zero.
    let bump = market.bump;
    let signer_seeds: &[&[u8]] = &[
        crate::state::MARKET_PDA_SEED.as_bytes(),
        market.base_token_mint.as_ref(),
        &[bump],
    ];

    // Helper to forward an instruction payload to the provided external program id
    let forward_cpi = |prog: &AccountInfo, ix_bytes: Vec<u8>| -> Result<()> {
        if ix_bytes.is_empty() { return Ok(()); }
        let instruction = Instruction::new_with_bytes(*prog.key, &ix_bytes, ctx.remaining_accounts.iter().map(|a| solana_program::instruction::AccountMeta { pubkey: *a.key, is_signer: a.is_signer, is_writable: a.is_writable }).collect());
        // ensure remaining accounts include no signers
        for a in ctx.remaining_accounts.iter() {
            if a.is_signer { return Err(error!(TokenMillError::InvalidMarketState)); }
        }
        invoke_signed(&instruction, &ctx.remaining_accounts, &[signer_seeds])?;
        Ok(())
    };

    // enforce whitelist
    if ctx.accounts.external_program.key().to_bytes() != [0u8;32] {
        if !ctx.accounts.config.cpi_whitelist.contains(&ctx.accounts.external_program.key()) {
            return Err(error!(TokenMillError::UnauthorizedMarket));
        }
        // cap remaining_accounts size
        if ctx.remaining_accounts.len() > ctx.accounts.config.max_forwarded_accounts as usize {
            return Err(error!(TokenMillError::InvalidMarketState));
        }
    }

    // Optionally forward create_lp_ix and then burn_lp_ix while checking LP mint supply
    if let Some(ix_bytes) = create_lp_ix {
        if ctx.accounts.external_program.key().to_bytes() != [0u8;32] {
            // capture supply before (if possible)
            let mut supply_before: u128 = 0;
            if ctx.accounts.lp_mint.data_is_empty() == false {
                if let Ok(m) = SplMint::unpack(&ctx.accounts.lp_mint.data.borrow()) {
                    supply_before = m.supply as u128;
                }
            }

            forward_cpi(&ctx.accounts.external_program.to_account_info(), ix_bytes)?;

            // capture supply after create
            let supply_after = if ctx.accounts.lp_mint.data_is_empty() == false {
                let m = SplMint::unpack(&ctx.accounts.lp_mint.data.borrow())?;
                m.supply as u128
            } else { 0u128 };

            if supply_after <= supply_before {
                return Err(error!(TokenMillError::InvalidMarketState));
            }
        }
    }

    if let Some(ix_bytes) = burn_lp_ix {
        if ctx.accounts.external_program.key().to_bytes() != [0u8;32] {
            forward_cpi(&ctx.accounts.external_program.to_account_info(), ix_bytes)?;

            // verify LP mint supply was burned (reduced to zero)
            let final_supply = if ctx.accounts.lp_mint.data_is_empty() == false {
                let m = SplMint::unpack(&ctx.accounts.lp_mint.data.borrow())?;
                m.supply as u128
            } else { 0u128 };
            if final_supply != 0u128 {
                return Err(error!(TokenMillError::InvalidMarketState));
            }
        }
    }

    // After forwarding CPIs and payouts, route remaining lamports in market PDA to buyback state
    let market_ai = ctx.accounts.market.to_account_info();
    let market_lamports = market_ai.lamports();
    if market_lamports > 0 {
        let transfer_amount = market_lamports.checked_sub(1).unwrap_or(0); // leave 1 lamport
        if transfer_amount > 0 {
            let ix_route = solana_program::system_instruction::transfer(&ctx.accounts.market.key(), &ctx.accounts.buyback_state.to_account_info().key(), transfer_amount as u64);
            invoke_signed(&ix_route, &[market_ai.clone(), ctx.accounts.buyback_state.to_account_info(), ctx.accounts.system_program.to_account_info()], &[signer_seeds])?;
            // update buyback_state bookkeeping
            let mut bb_mut = ctx.accounts.buyback_state.load_mut()?;
            bb_mut.total_buyback_lamports = bb_mut.total_buyback_lamports.checked_add(transfer_amount as u64).ok_or(error!(TokenMillError::MathOverflow))?;
        }
    }

    // Revoke authorities as final migration step: perform SPL Token set_authority CPIs
    let bump = market.bump;
    let seeds: &[&[u8]] = &[
        crate::state::MARKET_PDA_SEED.as_bytes(),
        market.base_token_mint.as_ref(),
        &[bump],
    ];

    // Revoke mint authority for base mint
    let base_mint_key = ctx.accounts.base_mint.key();
    let revoke_base_ix = spl_token::instruction::set_authority(
        &ctx.accounts.token_program.key(),
        &base_mint_key,
        None,
        SplAuthorityType::MintTokens,
        &ctx.accounts.market.key(),
        &[],
    )?;
    invoke_signed(
        &revoke_base_ix,
        &[
            ctx.accounts.base_mint.to_account_info(),
            ctx.accounts.market.to_account_info(),
            ctx.accounts.token_program.to_account_info(),
        ],
        &[seeds],
    )?;

    // Revoke freeze authority for base mint
    let revoke_freeze_ix = spl_token::instruction::set_authority(
        &ctx.accounts.token_program.key(),
        &base_mint_key,
        None,
        SplAuthorityType::FreezeAccount,
        &ctx.accounts.market.key(),
        &[],
    )?;
    invoke_signed(
        &revoke_freeze_ix,
        &[
            ctx.accounts.base_mint.to_account_info(),
            ctx.accounts.market.to_account_info(),
            ctx.accounts.token_program.to_account_info(),
        ],
        &[seeds],
    )?;

    // Also revoke for quote mint (if distinct)
    if ctx.accounts.quote_mint.key() != base_mint_key {
        let quote_mint_key = ctx.accounts.quote_mint.key();
        let revoke_quote_ix = spl_token::instruction::set_authority(
            &ctx.accounts.token_program.key(),
            &quote_mint_key,
            None,
            SplAuthorityType::MintTokens,
            &ctx.accounts.market.key(),
            &[],
        )?;
        invoke_signed(
            &revoke_quote_ix,
            &[
                ctx.accounts.quote_mint.to_account_info(),
                ctx.accounts.market.to_account_info(),
                ctx.accounts.token_program.to_account_info(),
            ],
            &[seeds],
        )?;

        let revoke_quote_freeze_ix = spl_token::instruction::set_authority(
            &ctx.accounts.token_program.key(),
            &quote_mint_key,
            None,
            SplAuthorityType::FreezeAccount,
            &ctx.accounts.market.key(),
            &[],
        )?;
        invoke_signed(
            &revoke_quote_freeze_ix,
            &[
                ctx.accounts.quote_mint.to_account_info(),
                ctx.accounts.market.to_account_info(),
                ctx.accounts.token_program.to_account_info(),
            ],
            &[seeds],
        )?;
    }

    market.mint_revoked = 1u8;
    market.freeze_revoked = 1u8;

    emit!(MigrationEvent { market: ctx.accounts.market.key(), triggered_by: ctx.accounts.authority.key(), total_buyback_lamports: bb.total_buyback_lamports });

    Ok(())
}
