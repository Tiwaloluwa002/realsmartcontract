use anchor_lang::prelude::*;
use crate::state::TokenMillConfig;
use crate::errors::TokenMillError;

#[derive(Accounts)]
pub struct UpdateMigrationThreshold<'info> {
    #[account(mut, has_one = authority @ TokenMillError::InvalidAuthority)]
    pub config: Account<'info, TokenMillConfig>,

    pub authority: Signer<'info>,
}

pub fn handler(ctx: Context<UpdateMigrationThreshold>, threshold_lamports: u64) -> Result<()> {
    let cfg = &mut ctx.accounts.config;
    cfg.migration_threshold_lamports = threshold_lamports;
    Ok(())
}
