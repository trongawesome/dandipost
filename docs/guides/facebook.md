# Connect a Facebook Page to Dandipost

## What you'll be able to do

- Publish posts with text, photos and videos to a Facebook Page you manage.
- Add comments under your post, if you turn on "Comments: post and reply" when you connect: each reply in a Dandipost thread becomes a comment from the Page, with text and at most one photo. It needs two more permissions in your app.
- Let Facebook hold a scheduled post, from 10 minutes to 30 days ahead, so it goes out even when your computer is off.
- Post a story instead of a post, give a short text-only post a coloured background, or mark a post as made with AI. These use the permissions you already give and need no extra setup. Stories and posts marked as made with AI are sent from your computer at their time, so it must be on. A video story also needs a storage bucket: see [storage-bucket.md](storage-bucket.md).

## What you won't

- Reach the public straight away. Your app stays in development mode (Meta's unreviewed test state). Meta says that anything created in development mode "can only be seen by role users": people with a role on your app. Your posts may be visible only to you until Meta reviews your app. Review needs Meta's App Review and Business Verification.
- Post to a personal Facebook profile. No app can: Meta removed posting to profiles (the `publish_actions` permission) in 2018 and posting to Groups in 2024, so its API only posts to Pages. Postiz, Buffer and Hootsuite have the same limit. Instead:
  - Make a Facebook Page for yourself (a public figure or creator Page) and connect that.
  - Let Dandipost post to your Page, then tap **Share** on that post in Facebook to put it on your profile.
  - Link your Instagram and Facebook in Meta's Accounts Center and let Instagram share your posts to Facebook. That's Meta's setting, not Dandipost's, and it isn't available for every account type.

If you would rather skip this setup, "Connect with Dandipost" will connect Facebook in one click with an app Meta has already reviewed. It is coming later and will be part of the paid service.

## Before you start

You will create a developer app: a registration that lets Dandipost post for you. It lives in your own Meta developer account. You don't need to publish it: unpublished, it works for you and anyone with a role on it.

- A Facebook account.
- A Facebook Page on which you can create content.
- A storage bucket connected in Dandipost, if you will post video stories. See [storage-bucket.md](storage-bucket.md).
- Dandipost open on the Facebook setup screen, so you can copy the values it shows you.

## Values Dandipost shows you

| Placeholder | What it is |
|---|---|
| `{{redirect_uri}}` | The return address: where Facebook sends you back to Dandipost after you sign in. It is Dandipost's sign-in page, `https://dandipost.com/oauth/`, unless you changed it in Dandipost. |

## Steps

1. Go to [developers.facebook.com/apps/creation](https://developers.facebook.com/apps/creation/) and sign in with Facebook. If asked, register as a developer first. <!-- unverified label -->
2. Enter an app name, for example `Dandipost for <your name>`, and your contact email. Click **Next**.
3. Select the use case **Manage everything on your Page**. Click **Next**.
4. When asked about a business portfolio, choose **I don't want to connect a business portfolio yet.** Click **Next**.
5. On the requirements screen, click **Next**.
6. Check the overview and click **Go to dashboard**.
7. In the left menu, click **Dashboard**, then open **Customize the Manage everything on your Page use case**.
8. Click **Add** next to `pages_show_list`. Dandipost uses it to list your Pages when you sign in. <!-- unverified label: it may already be added -->
9. Click **Add** next to `pages_manage_posts`.
10. Click **Add** next to `pages_read_engagement`.
11. Only if you turn on **Comments: post and reply** in Dandipost: click **Add** next to `pages_manage_engagement`, and also next to `pages_read_user_content`. Dandipost uses the first to post thread replies as comments on your post. Meta will not accept it unless the second is added too. Leave this step out if you won't post threads: Dandipost then does not ask for either.
12. Only if you turn on **Also read statistics (Analytics)** in Dandipost: click **Add** next to `read_insights`. Dandipost uses it to read the Page's views, engagement and follows, and the statistics of each post, on the Analytics screen. Leave this step out if you won't use Analytics: Dandipost then does not ask for it. <!-- unverified label: read_insights is documented for Page insights; not yet checked that this use case lists it -->
13. In the left menu, click **Facebook Login for Business**, then **Settings**. <!-- unverified label: named in Meta's Pages guide, not confirmed for this use case -->
14. Under **Client OAuth settings**, paste `{{redirect_uri}}` into **Valid OAuth redirect URIs**, exactly as Dandipost shows it, with the slash at the end. Unless you changed it in Dandipost, it is `https://dandipost.com/oauth/`.
15. Click **Save changes**.
16. In the left menu, open **App settings**, then **Basic**. <!-- unverified label -->
17. Copy the **App ID**.
18. Click **Show** next to **App secret**, enter your Facebook password if asked, and copy it. <!-- unverified label -->
19. In Dandipost, paste both values and click the button to sign in. Your browser opens Facebook. Choose your Page and approve every permission.

## Optional permissions

Dandipost's setup screen has two choices that ask Facebook for more. Both start unticked. Tick one only after you add its permission to your app: if Dandipost asks for a permission your app doesn't have, Facebook stops the whole sign-in on its own page ("Invalid Scopes: ..." or "This content isn't available at the moment") and never sends you back to Dandipost.

When you tick a choice, Dandipost shows the same steps as below and asks you to tick **I've added it** before it signs in. If Facebook still shows "Invalid Scopes", Dandipost offers **Connect without** that choice after about 20 seconds. If you approve the sign-in but don't grant the permission, Dandipost connects the Page anyway and tells you which choice is off. You can turn a choice on later: add the permission, then reconnect the channel with the choice ticked. A reconnect starts with only the choices Facebook granted last time.

The labels on Meta's screens change. Look for the words below rather than an exact place. Labels marked *unverified* were not yet seen on a real Meta dashboard.

### Optional: comments

For **Comments: post and reply** (CLI: `--option comments`). Dandipost posts each reply in a thread as a comment from the Page. Needs `pages_manage_engagement` and `pages_read_user_content`: Meta refuses the first unless the second is added too.

1. On developers.facebook.com, open the app you use with Dandipost.
2. Open the use case named "Manage everything on your Page" (look in the left menu, or under Use cases on the dashboard).
3. Open its list of permissions: look for **Permissions and features**, or a **Customize** button. *Unverified: the name of this page for the Page use case.*
4. Find `pages_manage_engagement` and `pages_read_user_content` in that list and click **Add** next to each one.
5. Check that the list now shows them as added.

### Optional: statistics

For **Also read statistics (Analytics)** (CLI: `--option analytics`). Dandipost reads the Page's views, engagement and follows, and each post's statistics, on the Analytics screen. Needs `read_insights`.

1. On developers.facebook.com, open the app you use with Dandipost.
2. Open the use case named "Manage everything on your Page" (look in the left menu, or under Use cases on the dashboard).
3. Open its list of permissions: look for **Permissions and features**, or a **Customize** button. *Unverified: the name of this page for the Page use case.*
4. Find `read_insights` in that list and click **Add** next to it. *Unverified: that this use case lists `read_insights`.*
5. Check that the list now shows it as added.

## Copy these into Dandipost

| On Meta's screen (App settings, Basic) | Dandipost field |
|---|---|
| App ID | Client ID |
| App secret | Client secret |

Keep the App secret private. If it leaks, reset it on the same Basic page.

## If something goes wrong

| Problem | Fix |
|---|---|
| Facebook says the address is not allowed | The address in Valid OAuth redirect URIs differs from Dandipost's. Copy `{{redirect_uri}}` from Dandipost again and paste it exactly. |
| Your Page is not in the list during sign-in, or fewer Pages than you ticked | Facebook remembers which Pages you chose for your app last time and reuses that choice. Sign in again, click **Edit settings** (or **Edit previous settings**) on Facebook's first screen and tick the Page. If Facebook skips the Pages step, change it on Facebook instead: **Settings & privacy**, then **Settings**, then **Business integrations**, your app, **View and edit**. Dandipost lists every Page the sign-in covers, including Pages held through a business portfolio, which Facebook's own Page list can leave out. You need permission to create content on the Page. |
| Facebook shows "Invalid Scopes" followed by a permission name, or "This content isn't available at the moment", when you sign in | Dandipost asked for a permission that is not added to your developer app. Go back to the permission steps, click **Add** next to the permission Facebook named, then sign in again. If it is the permission of a choice under "Optional permissions" and you don't need that choice, click **Connect without** it in Dandipost (or untick it) instead. |
| You are not sure whether to publish the app | Leave it unpublished. An unpublished app works for you and anyone with a role on it. |
| Dandipost says a permission is missing | Go back to the permission steps and check that `pages_show_list`, `pages_manage_posts` and `pages_read_engagement` are added, plus `pages_manage_engagement` and `pages_read_user_content` if you turned on "Comments: post and reply". Then sign in again and approve every permission. |
| Dandipost says thread replies need permission to comment | The channel was connected without "Comments: post and reply". Add `pages_manage_engagement` and `pages_read_user_content` to your app, then reconnect the channel in Dandipost with that choice turned on. Or post without replies. |
| Friends cannot see your posts | Expected for an unreviewed app: development mode posts are visible to people with a role on the app. Add them under App roles, use "Connect with Dandipost" when it is available, or submit your app for App Review. |
| "access_denied" | You cancelled the Facebook screen. Start again and approve. |
| Analytics says statistics need one more permission | The channel was connected without "Also read statistics (Analytics)", so Facebook never granted `read_insights` (without it Facebook answers with empty statistics, so Dandipost checks first). Adding the permission to your app does not change a channel that is already connected. Add `read_insights` to your app, click **Reconnect channel** on the Analytics screen (the choice is turned on for you), approve every permission, then click **Check again**. **Check again** asks Facebook for the channel's permissions again. |

## Sources

- https://developers.facebook.com/docs/development/create-an-app
- https://developers.facebook.com/documentation/pages-api/create-an-app
- https://developers.facebook.com/documentation/development/create-an-app/use-cases-permission-mapping
- https://developers.facebook.com/docs/pages-api/getting-started
- https://developers.facebook.com/docs/graph-api/reference/object/comments/ (commenting needs `pages_manage_engagement`)
- https://developers.facebook.com/docs/facebook-login/guides/advanced/manual-flow
- https://developers.facebook.com/docs/development/create-an-app/app-dashboard/basic-settings
- https://developers.facebook.com/docs/development/build-and-test/app-modes
- docs/PLATFORM-RULES.md (checked 2026-12-10)
