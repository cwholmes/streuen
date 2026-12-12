use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Tabs, Widget},
};

pub struct NavBar {
    index: usize,
    dm_count: usize,
    channel_count: usize,
    connected_peers: usize,
}

impl NavBar {
    pub fn navigate(&mut self, index: usize) {
        self.index = index;
    }

    pub fn update_counts(&mut self, dm_count: usize, channel_count: usize, connected_peers: usize) {
        self.dm_count = dm_count;
        self.channel_count = channel_count;
        self.connected_peers = connected_peers;
    }
}

impl Default for NavBar {
    fn default() -> Self {
        Self {
            index: 0,
            dm_count: 0,
            channel_count: 0,
            connected_peers: 0,
        }
    }
}

impl Widget for &NavBar {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let titles = [
            ("1", "Home".to_string()),
            ("2", format!("Direct Messages ({})", self.dm_count)),
            ("3", format!("Channels ({})", self.channel_count)),
            ("4", "Settings".to_string()),
            ("5", "Help".to_string()),
        ];

        let nav_spans: Vec<Line> = titles
            .iter()
            .map(|(num, label)| {
                Line::from(vec![
                    Span::styled(
                        format!("[{num}] "),
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(label.clone()),
                ])
            })
            .collect();

        let peer_indicator = if self.connected_peers > 0 {
            format!(" Streuen P2P · ● {} peer(s) ", self.connected_peers)
        } else {
            " Streuen P2P · ○ searching... ".to_string()
        };

        let block = Block::default()
            .title(peer_indicator)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Cyan));

        let tabs = Tabs::new(nav_spans)
            .block(block)
            .select(self.index)
            .divider(Span::styled(" │ ", Style::default().fg(Color::DarkGray)))
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
            .style(Style::default().fg(Color::White));

        tabs.render(area, buf);
    }
}
