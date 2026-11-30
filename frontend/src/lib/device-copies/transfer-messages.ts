/** What the page asks the transfer worker. */
export type TransferRequest =
  | {
      type: 'chunk';
      request: number;
      id: string;
      url: string;
      headers: Record<string, string>;
      /** The first byte to fetch; what the file holds beyond it is dropped. */
      position: number;
      /** The last byte to fetch. */
      end: number;
    }
  /** Lets go of the media file of copy `id`, stopping its chunk in flight. */
  | { type: 'close'; request: number; id: string };
/** How the transfer worker answers. */
export type TransferReply =
  | { type: 'written'; request: number; received: number }
  | {
      type: 'refused';
      request: number;
      status: number;
      code: string;
      message: string;
    }
  | {
      type: 'failed';
      request: number;
      message: string;
      /** The device has no room for more. */
      full?: boolean;
    }
  | { type: 'closed'; request: number }
  /** How far a chunk in flight got; its request is still answered once it ends. */
  | { type: 'progress'; request: number; received: number };
