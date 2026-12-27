use agentroom_shared::{PageMeta, PageQuery};

pub fn skip(q: &PageQuery) -> u64 {
    (q.page - 1) * q.limit
}

pub fn meta(q: &PageQuery, total: u64) -> PageMeta {
    PageMeta {
        page: q.page,
        limit: q.limit,
        total,
        pages: total.div_ceil(q.limit),
    }
}
