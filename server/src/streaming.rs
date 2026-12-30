use crate::{capture, display, live_h264};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::{Json, Router, routing::post};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc, watch};
use webrtc::api::APIBuilder;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::{MIME_TYPE_H264, MediaEngine};
use webrtc::interceptor::registry::Registry;
use webrtc::media::Sample;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::sdp_type::RTCSdpType;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use webrtc::rtp_transceiver::RTCPFeedback;
use webrtc::rtp_transceiver::rtp_codec::{
    RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType,
};
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;

type StreamError = Box<dyn std::error::Error + Send + Sync>;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(15);

struct StreamState {
    display_name: Option<String>,
    slot: Arc<Semaphore>,
}

#[tokio::main]
pub async fn serve(address: SocketAddr, display_name: Option<String>) -> Result<(), StreamError> {
    let listener = tokio::net::TcpListener::bind(address).await?;
    let bound_address = listener.local_addr()?;
    println!("WebRTC signaling: POST http://{bound_address}/offer");
    axum::serve(listener, routes(display_name))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn routes(display_name: Option<String>) -> Router {
    Router::new()
        .route("/offer", post(accept_offer))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(Arc::new(StreamState {
            display_name,
            slot: Arc::new(Semaphore::new(1)),
        }))
}

async fn accept_offer(
    State(state): State<Arc<StreamState>>,
    Json(offer): Json<RTCSessionDescription>,
) -> Result<Json<RTCSessionDescription>, (StatusCode, String)> {
    if offer.sdp_type != RTCSdpType::Offer {
        return Err((StatusCode::BAD_REQUEST, "Expected an SDP offer".into()));
    }
    let slot = Arc::clone(&state.slot).try_acquire_owned().map_err(|_| {
        (
            StatusCode::CONFLICT,
            "A streaming session is already active".into(),
        )
    })?;
    let mut media_engine = MediaEngine::default();
    let codec = h264_codec();
    media_engine
        .register_codec(
            RTCRtpCodecParameters {
                capability: codec.clone(),
                payload_type: 96,
                ..Default::default()
            },
            RTPCodecType::Video,
        )
        .map_err(internal_error)?;
    let registry = register_default_interceptors(Registry::new(), &mut media_engine)
        .map_err(internal_error)?;
    let api = APIBuilder::new()
        .with_media_engine(media_engine)
        .with_interceptor_registry(registry)
        .build();
    let peer = api
        .new_peer_connection(RTCConfiguration::default())
        .await
        .map_err(internal_error)?;
    let (state_tx, mut connection) = watch::channel(RTCPeerConnectionState::New);
    peer.on_peer_connection_state_change(Box::new(move |new_state| {
        let _ = state_tx.send(new_state);
        Box::pin(async {})
    }));
    let track = Arc::new(TrackLocalStaticSample::new(
        codec,
        "screen".into(),
        "vifrost".into(),
    ));
    let negotiate = async {
        let sender = peer
            .add_track(track.clone())
            .await
            .map_err(internal_error)?;
        peer.set_remote_description(offer).await.map_err(|error| {
            (
                StatusCode::BAD_REQUEST,
                format!("SDP offer rejected: {error}"),
            )
        })?;
        let answer = peer.create_answer(None).await.map_err(internal_error)?;
        if !answer.sdp.lines().any(|line| {
            line.strip_prefix("m=video ")
                .is_some_and(|media| !media.starts_with("0 "))
        }) {
            return Err((
                StatusCode::BAD_REQUEST,
                "Offer did not negotiate H.264 video".into(),
            ));
        }
        let mut gathered = peer.gathering_complete_promise().await;
        peer.set_local_description(answer)
            .await
            .map_err(internal_error)?;
        tokio::time::timeout(CONNECTION_TIMEOUT, gathered.recv())
            .await
            .map_err(|_| {
                (
                    StatusCode::GATEWAY_TIMEOUT,
                    "ICE gathering timed out".into(),
                )
            })?;
        let answer = peer
            .local_description()
            .await
            .ok_or_else(|| internal_error("Missing local SDP answer"))?;
        Ok((sender, answer))
    };
    let (sender, answer) = match negotiate.await {
        Ok(negotiated) => negotiated,
        Err(error) => {
            let _ = peer.close().await;
            return Err(error);
        }
    };
    let display_name = state.display_name.clone();
    tokio::spawn(async move {
        let _slot = slot;
        if let Err(error) = async {
            tokio::time::timeout(CONNECTION_TIMEOUT, wait_for_connection(&mut connection))
                .await??;
            let keyframe = Arc::new(AtomicBool::new(false));
            let rtcp_keyframe = Arc::clone(&keyframe);
            let feedback = tokio::spawn(async move {
                while let Ok((packets, _)) = sender.read_rtcp().await {
                    if packets.iter().any(|packet| {
                        packet.as_any().is::<PictureLossIndication>()
                            || packet.as_any().is::<FullIntraRequest>()
                    }) {
                        rtcp_keyframe.store(true, Ordering::Relaxed);
                    }
                }
            });
            println!("WebRTC peer connected");
            let result = stream_frames(display_name, keyframe, track, connection).await;
            feedback.abort();
            result
        }
        .await
        {
            eprintln!("WebRTC streaming session ended: {error}");
        }
        let _ = peer.close().await;
    });
    Ok(Json(answer))
}

async fn wait_for_connection(
    connection: &mut watch::Receiver<RTCPeerConnectionState>,
) -> Result<(), StreamError> {
    loop {
        match *connection.borrow_and_update() {
            RTCPeerConnectionState::Connected => return Ok(()),
            RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed => {
                return Err("Peer connection failed before media started".into());
            }
            _ => {}
        }
        connection.changed().await?;
    }
}

async fn stream_frames(
    display_name: Option<String>,
    keyframe_requested: Arc<AtomicBool>,
    track: Arc<TrackLocalStaticSample>,
    mut connection: watch::Receiver<RTCPeerConnectionState>,
) -> Result<(), StreamError> {
    let (frames, mut incoming) = mpsc::channel(3);
    let worker = tokio::task::spawn_blocking(move || {
        let display = display_name
            .as_deref()
            .map(display::find_display)
            .transpose()?;
        let (capture, _, ()) =
            capture::capture_display(display, true, |capture| capture.capture_snapshot())?;
        live_h264::encode(capture, &frames, &keyframe_requested)
    });
    let send_result = async {
        loop {
            tokio::select! {
                state = connection.changed() => {
                    if state.is_err() || *connection.borrow_and_update() != RTCPeerConnectionState::Connected {
                        break;
                    }
                }
                data = incoming.recv() => {
                    let Some(data) = data else { break };
                    track.write_sample(&Sample {
                        data: data.into(),
                        duration: live_h264::FRAME_DURATION,
                        ..Default::default()
                    }).await?;
                }
            }
        }
        Ok::<(), StreamError>(())
    }.await;
    drop(incoming);
    let worker_result = worker.await?;
    send_result?;
    worker_result?;
    Ok(())
}

fn h264_codec() -> RTCRtpCodecCapability {
    RTCRtpCodecCapability {
        mime_type: MIME_TYPE_H264.into(),
        clock_rate: 90_000,
        sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f"
            .into(),
        rtcp_feedback: vec![
            RTCPFeedback {
                typ: "nack".into(),
                parameter: "pli".into(),
            },
            RTCPFeedback {
                typ: "ccm".into(),
                parameter: "fir".into(),
            },
        ],
        ..Default::default()
    }
}

fn internal_error(error: impl std::fmt::Display) -> (StatusCode, String) {
    eprintln!("WebRTC setup failed: {error}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "WebRTC setup failed".into(),
    )
}
