use anyhow::Result;
use clap::{Parser, Subcommand};
use voyager_client_core::VoyagerClient;
use voyager_protocol::abr::NetworkTelemetry;
use voyager_protocol::device::DeviceProfile;
use voyager_protocol::media::VideoCodecFormat;
use voyager_protocol::pairing::PairingTicket;

#[derive(Parser)]
#[command(
    name = "voyager-gc-client",
    version,
    about = "Voyager GC: Portable Rust Client & Stream Benchmark CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Open the Voyager desktop player.
    Player {
        #[arg(long)]
        no_browser: bool,
    },
    /// Connect to a running Voyager GC host via its voyager://v1/... pairing ticket
    Connect {
        #[arg(long)]
        ticket: String,
        #[arg(long, default_value_t = 720)]
        height: u32,
        #[arg(long, default_value_t = 60)]
        fps: u32,
        /// Optional number of live encrypted desktop frames to stream and verify
        #[arg(long, default_value_t = 0)]
        stream_frames: u32,
        /// Video codec for live stream benchmark: h264 or jpeg
        #[arg(long, default_value = "h264")]
        codec: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli
        .command
        .unwrap_or(Commands::Player { no_browser: false })
    {
        Commands::Player { no_browser } => {
            return voyager_client_core::player::run(no_browser).await
        }
        Commands::Connect {
            ticket,
            height,
            fps,
            stream_frames,
            codec,
        } => {
            let parsed = PairingTicket::decode_uri(&ticket)?;
            let profile = DeviceProfile::midrange_20_9_60fps("CLI-Mobile-Emulator");
            let client = VoyagerClient::connect_with_ticket(
                &parsed,
                "Voyager-CLI-Test".into(),
                profile,
                height,
                fps,
            )
            .await?;

            println!("Connected to Host : {}", client.host_name);
            println!("Connection Path   : {:?}", client.connection_path);
            println!("Host Encoder      : {}", client.encoder_backend);
            println!(
                "Negotiated Stream : {}x{} @ {}fps ({:?}, initial {} kbps, bt_guard={})",
                client.negotiated.width,
                client.negotiated.height,
                client.negotiated.fps,
                client.negotiated.codec,
                client.negotiated.initial_bitrate_kbps,
                client.negotiated.bt_coexistence_guard
            );

            let rtt = client.measure_rtt_ms().await?;
            println!("Encrypted UDP RTT : {:.2} ms", rtt);

            let games = client.fetch_library().await?;
            println!("Remote Game Library ({} titles):", games.len());
            for (idx, g) in games.iter().enumerate() {
                println!("  [{:02}] {} ({:?})", idx + 1, g.title, g.source);
            }

            let abr = client
                .send_telemetry(NetworkTelemetry {
                    rtt_ms: rtt,
                    jitter_ms: 1.5,
                    packet_loss_pct: 0.0,
                    decode_ms: 13.0,
                    client_queue_frames: 0,
                })
                .await?;
            println!(
                "ABR Decision      : {} kbps, FEC {}%, state={:?}",
                abr.target_bitrate_kbps, abr.fec_percentage, abr.state
            );

            if stream_frames > 0 {
                let req_codec = if codec.eq_ignore_ascii_case("jpeg") {
                    VideoCodecFormat::JpegBaseline
                } else {
                    VideoCodecFormat::H264AnnexB
                };
                let target = client.negotiated;
                let report = client
                    .run_live_stream_benchmark(
                        u16::try_from(target.width)?,
                        u16::try_from(target.height)?,
                        u8::try_from(target.fps)?,
                        stream_frames,
                        req_codec,
                    )
                    .await?;
                println!("\n=== Live Encrypted Video + WASAPI Audio + XOR-FEC Benchmark ===");
                println!("Active Codec      : {:?}", report.codec);
                println!(
                    "Frames Received   : {}/{} (valid: {}, keyframes: {})",
                    report.frames_received, stream_frames, report.valid_frames, report.keyframes
                );
                println!(
                    "Audio Loopback    : {} ADPCM packets ({} decoded PCM samples)",
                    report.audio_frames_received, report.decoded_audio_samples
                );
                println!(
                    "Effective FPS     : {:.1} fps ({:.2}s)",
                    report.effective_fps, report.elapsed_secs
                );
                println!("Avg Frame Size    : {:.1} KB", report.avg_frame_kb);
                println!("UDP Throughput    : {:.2} Mbps", report.throughput_mbps);
                println!(
                    "Capture-to-Client : {:.2} ms avg",
                    report.avg_frame_latency_ms
                );
                println!(
                    "FEC / Drops       : {} recovered, {} dropped",
                    report.fec_recoveries, report.dropped_incomplete_frames
                );
            }
        }
    }
    Ok(())
}
