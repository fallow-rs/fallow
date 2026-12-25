import { Component, inject } from "@angular/core";
import { UserService } from "./user.service";

@Component({
  selector: "app-root",
  standalone: true,
  template: "<p>{{ user.name }}</p>",
})
export class AppComponent {
  readonly user = inject(UserService);
}
