//! Serde implementations for the stats result types (split out of
//! `stats.rs` for the <=400 LOC/file rule). Field names match the TS
//! return object exactly; non-finite floats use the crate sentinels.

use crate::stats::{PairExtreme, PairStat, PairStats, TradeStats};
use serde::{Serialize, Serializer};

impl Serialize for PairStat {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(3))?;
        map.serialize_entry("pnl", &crate::ser_f64(self.pnl))?;
        map.serialize_entry("trades", &self.trades)?;
        map.serialize_entry("wins", &self.wins)?;
        map.end()
    }
}

impl Serialize for PairExtreme {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("symbol", &self.symbol)?;
        map.serialize_entry("pnl", &crate::ser_f64(self.pnl))?;
        map.end()
    }
}

impl Serialize for PairStats {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

impl Serialize for TradeStats {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let f = crate::ser_f64;
        let mut m = s.serialize_map(Some(45))?;
        m.serialize_entry("netProfit", &f(self.net_profit))?;
        m.serialize_entry("grossProfit", &f(self.gross_profit))?;
        m.serialize_entry("grossLoss", &f(self.gross_loss))?;
        m.serialize_entry("winRate", &f(self.win_rate))?;
        m.serialize_entry("profitFactor", &f(self.profit_factor))?;
        m.serialize_entry("avgWin", &f(self.avg_win))?;
        m.serialize_entry("avgLoss", &f(self.avg_loss))?;
        m.serialize_entry("rrRatio", &f(self.rr_ratio))?;
        m.serialize_entry("totalTrades", &self.total_trades)?;
        m.serialize_entry("numWins", &self.num_wins)?;
        m.serialize_entry("numLosses", &self.num_losses)?;
        m.serialize_entry("numBE", &self.num_be)?;
        m.serialize_entry("maxConsecutiveWins", &self.max_consecutive_wins)?;
        m.serialize_entry("maxConsecutiveLosses", &self.max_consecutive_losses)?;
        m.serialize_entry("largestProfit", &f(self.largest_profit))?;
        m.serialize_entry("largestLoss", &f(self.largest_loss))?;
        m.serialize_entry("totalCommissions", &f(self.total_commissions))?;
        m.serialize_entry("totalFees", &f(self.total_fees))?;
        m.serialize_entry("totalSwap", &f(self.total_swap))?;
        m.serialize_entry("avgHoldTime", &f(self.avg_hold_time))?;
        m.serialize_entry("avgWinHoldTime", &f(self.avg_win_hold_time))?;
        m.serialize_entry("avgLossHoldTime", &f(self.avg_loss_hold_time))?;
        m.serialize_entry("avgBEHoldTime", &f(self.avg_be_hold_time))?;
        m.serialize_entry("avgTradePnL", &f(self.avg_trade_pnl))?;
        m.serialize_entry("openTrades", &self.open_trades)?;
        m.serialize_entry("totalTradingDays", &self.total_trading_days)?;
        m.serialize_entry("winningDays", &self.winning_days)?;
        m.serialize_entry("losingDays", &self.losing_days)?;
        m.serialize_entry("breakevenDays", &self.breakeven_days)?;
        m.serialize_entry("avgDailyPnL", &f(self.avg_daily_pnl))?;
        m.serialize_entry("avgWinningDay", &f(self.avg_winning_day))?;
        m.serialize_entry("avgLosingDay", &f(self.avg_losing_day))?;
        m.serialize_entry("largestWinDay", &f(self.largest_win_day))?;
        m.serialize_entry("largestLossDay", &f(self.largest_loss_day))?;
        m.serialize_entry("tradeExpectancy", &f(self.trade_expectancy))?;
        m.serialize_entry("maxDrawdown", &f(self.max_drawdown))?;
        m.serialize_entry("avgDrawdown", &f(self.avg_drawdown))?;
        m.serialize_entry("maxConsecutiveWinDays", &self.max_consecutive_win_days)?;
        m.serialize_entry("maxConsecutiveLossDays", &self.max_consecutive_loss_days)?;
        m.serialize_entry("pairStats", &self.pair_stats)?;
        m.serialize_entry("bestPair", &self.best_pair)?;
        m.serialize_entry("worstPair", &self.worst_pair)?;
        m.serialize_entry("avgPlannedR", &f(self.avg_planned_r))?;
        m.serialize_entry("avgRealizedR", &f(self.avg_realized_r))?;
        m.serialize_entry("validRealizedRCount", &self.valid_realized_r_count)?;
        m.end()
    }
}
