//! ProtoOA payload-type constants (split from `ctrader`).

/// ProtoOA payload types used by the trade/accounts/harvester handlers.
pub mod pt {
    /// Application auth request.
    pub const APPLICATION_AUTH_REQ: i64 = 2100;
    /// Account auth request.
    pub const ACCOUNT_AUTH_REQ: i64 = 2102;
    /// New order.
    pub const NEW_ORDER_REQ: i64 = 2106;
    /// Cancel order.
    pub const CANCEL_ORDER_REQ: i64 = 2108;
    /// Amend order.
    pub const AMEND_ORDER_REQ: i64 = 2109;
    /// Amend position SL/TP.
    pub const AMEND_POSITION_SLTP_REQ: i64 = 2110;
    /// Close position.
    pub const CLOSE_POSITION_REQ: i64 = 2111;
    /// Asset list.
    pub const ASSET_LIST_REQ: i64 = 2112;
    /// Symbols list.
    pub const SYMBOLS_LIST_REQ: i64 = 2114;
    /// Symbol by id.
    pub const SYMBOL_BY_ID_REQ: i64 = 2116;
    /// Symbols for conversion.
    pub const SYMBOLS_FOR_CONVERSION_REQ: i64 = 2118;
    /// Trader (account summary).
    pub const TRADER_REQ: i64 = 2121;
    /// Reconcile (positions + orders).
    pub const RECONCILE_REQ: i64 = 2124;
    /// Subscribe spots.
    pub const SUBSCRIBE_SPOTS_REQ: i64 = 2127;
    /// Unsubscribe spots.
    pub const UNSUBSCRIBE_SPOTS_REQ: i64 = 2129;
    /// Spot update event.
    pub const SPOT_EVENT: i64 = 2131;
    /// Deal list.
    pub const DEAL_LIST_REQ: i64 = 2133;
    /// Trendbars.
    pub const GET_TRENDBARS_REQ: i64 = 2137;
    /// Expected margin.
    pub const EXPECTED_MARGIN_REQ: i64 = 2139;
    /// Error response.
    pub const ERROR_RES: i64 = 2142;
    /// Cash-flow history.
    pub const CASH_FLOW_HISTORY_LIST_REQ: i64 = 2143;
    /// Tick data.
    pub const GET_TICKDATA_REQ: i64 = 2145;
    /// Accounts by access token.
    pub const GET_ACCOUNTS_BY_TOKEN_REQ: i64 = 2149;
    /// ctid profile by token.
    pub const GET_CTID_PROFILE_BY_TOKEN_REQ: i64 = 2151;
    /// Asset class list.
    pub const ASSET_CLASS_LIST_REQ: i64 = 2153;
    /// Symbol category.
    pub const SYMBOL_CATEGORY_REQ: i64 = 2160;
    /// Margin call list.
    pub const MARGIN_CALL_LIST_REQ: i64 = 2167;
    /// Order list.
    pub const ORDER_LIST_REQ: i64 = 2175;
    /// Dynamic leverage.
    pub const GET_DYNAMIC_LEVERAGE_REQ: i64 = 2177;
    /// Deals by position.
    pub const DEAL_LIST_BY_POSITION_ID_REQ: i64 = 2179;
    /// Order details.
    pub const ORDER_DETAILS_REQ: i64 = 2181;
    /// Orders by position.
    pub const ORDER_LIST_BY_POSITION_ID_REQ: i64 = 2183;
    /// Deal offsets.
    pub const DEAL_OFFSET_LIST_REQ: i64 = 2185;
    /// Unrealized PnL.
    pub const GET_POSITION_UNREALIZED_PNL_REQ: i64 = 2187;
    /// Heartbeat event.
    pub const HEARTBEAT_EVENT: i64 = 51;
}
