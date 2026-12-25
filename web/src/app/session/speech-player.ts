import { Component, input, output } from '@angular/core';
import { MatButtonModule } from '@angular/material/button';
import type { Speech } from './speech';

/** The state of reading aloud, and once all audio is there, a player for it. */
@Component({
  selector: 'app-speech-player',
  imports: [MatButtonModule],
  template: `
    @if (speech().error(); as error) {
      <span class="status">Cannot read aloud: {{ error }}</span>
    } @else if (speech().url(); as url) {
      <audio
        controls
        [src]="url"
        (loadedmetadata)="takeOver($any($event.target))"
        (play)="speech().stopStream()"
      ></audio>
    } @else {
      <span class="status">
        @if (speech().received(); as seconds) {
          Streaming, {{ seconds.toFixed(0) }} s so far…
        } @else {
          Preparing audio…
        }
      </span>
      <button matButton aria-label="Stop reading aloud" (click)="stopped.emit()">Stop</button>
    }
  `,
  styles: `
    :host {
      display: flex;
      align-items: center;
      gap: 8px;
      margin: 4px 0;
    }
    audio {
      display: block;
      width: 100%;
      margin-bottom: 6px;
    }
    .status {
      display: flex;
      align-items: center;
      min-height: 26px;
      font-size: 0.8em;
      opacity: 0.7;
    }
  `,
})
export class SpeechPlayer {
  readonly speech = input.required<Speech>();
  /** Stop was tapped, before the player with its own controls shows. */
  readonly stopped = output();

  /** The whole audio is there: the player goes on where the stream is. */
  protected takeOver(audio: HTMLAudioElement) {
    const speech = this.speech();
    const at = speech.position();
    // Played to the end already; starting would begin again from the top.
    if (at >= audio.duration - 0.1) return speech.stopStream();
    audio.currentTime = at;
    audio.play().catch(() => {});
  }
}
